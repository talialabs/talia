//! The agent step: the thread it starts or continues, the turn it watches to
//! its end, and the turns a cancelled run stops. Upstream:
//! `WorkflowAgentThreads.ts`, `settleTurn` of `workflowAgent.ts`, and
//! `seeTurn` and `stopSteps` of `WorkflowEngine.ts`.
//!
//! The rounds, the corrections and the pauses are the body's
//! (`host/host.mjs`). What a turn is started under derives from the step's key,
//! so a start asked for again after a restart finds the turn it already
//! started. What is watched is a wait of its own, so a watch cut off with the
//! server goes on with the next one.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use futures_util::StreamExt as _;
use serde_json::{Map, Value, json};
use sha2::{Digest as _, Sha256};
use talia_contracts::OrchestrationV2TurnItemStatus as TurnItemStatus;
use talia_kernel::{
    DispatchOptions, Dispatched, Dispatcher, ProviderSnapshots, ReadError, Reads, RecordFilter,
    ServerLaunches, WorkflowLaunch, WorktreeRestore,
};
use talia_kernel::{Env, LinkedEnvironments};
use talia_model::{ClientCommand, RecordField, Run, RunStatus, ThreadId, ThreadRecords, TurnItem};
use talia_rules::TurnItemFields;
use talia_shell::ProjectShells;
use tokio::task::AbortHandle;

use crate::definitions::END_STEP;
use crate::engine::{Engine, RunError, locked};
use crate::host::Answer;
use crate::linked::{There, Tries, Unread, Unstopped};
use crate::references;
use crate::runs::Open;
use crate::store;
use crate::waits::token;

/// What agent steps act through. Without them a step fails and says so.
#[derive(Clone)]
pub(crate) struct Agents {
    pub(crate) launches: Arc<dyn ServerLaunches>,
    pub(crate) dispatcher: Arc<dyn Dispatcher>,
    pub(crate) reads: Arc<dyn Reads>,
    pub(crate) providers: Option<Arc<dyn ProviderSnapshots>>,
    pub(crate) projects: Arc<dyn ProjectShells>,
    pub(crate) worktrees: Option<Arc<dyn WorktreeRestore>>,
    /// The user's other environments, for a step that names one.
    pub(crate) linked: Option<Arc<dyn LinkedEnvironments>>,
    /// This server's environment id.
    pub(crate) environment: String,
}

/// The agent steps' part of an engine.
#[derive(Default)]
pub(crate) struct Turns {
    /// The waits whose turn is being watched.
    watching: HashMap<(String, String), AbortHandle>,
    /// The starts under way, by run. A run cancelled meanwhile keeps its agent
    /// steps open until they are over, so their turns are still stopped.
    starting: HashMap<String, usize>,
}

impl Turns {
    /// Ends every watch. The waits stay, for the next engine.
    pub(crate) fn abort(&mut self) {
        for (_, watch) in self.watching.drain() {
            watch.abort();
        }
    }
}

/// How often a turn under way is looked at.
const POLL: Duration = Duration::from_millis(200);
/// How long the link from an agent's thread to its issue may take.
const ISSUE_LINK_TIMEOUT: Duration = Duration::from_secs(30);
/// How long a stop may take.
const STOP_TIMEOUT: Duration = Duration::from_secs(30);
/// How many turns, and how many cancelled runs, are stopped at a time.
const STOP_CONCURRENCY: usize = 4;
/// How long the answer of a turn found over, past its step's time, is read.
const ENDED_READ: Duration = Duration::from_secs(5);
/// The name of the reason a stop gives.
const STOPPED_FOR: &str = "Its workflow run was cancelled";

/// `launchOnContinue`
const LAUNCH_ON_CONTINUE: &str = "`workspace`, `runtimeMode` and `interactionMode` shape a new \
                                  thread. A continued `thread` keeps how it started.";

struct Starting<'a> {
    engine: &'a Engine,
    run_id: &'a str,
}

impl Drop for Starting<'_> {
    fn drop(&mut self) {
        let mut turns = locked(&self.engine.turns);
        if let Some(count) = turns.starting.get_mut(self.run_id) {
            *count -= 1;
            if *count == 0 {
                turns.starting.remove(self.run_id);
            }
        }
    }
}

/// How a turn ended (`AgentResult`).
struct Ended {
    ending: &'static str,
    detail: String,
    reply: String,
    output: Option<Value>,
}

impl Ended {
    fn without_reply(ending: &'static str, detail: String) -> Self {
        Self {
            ending,
            detail,
            reply: String::new(),
            output: None,
        }
    }

    fn json(self) -> Value {
        let mut value =
            json!({ "ending": self.ending, "detail": self.detail, "reply": self.reply });
        if let Some(output) = self.output {
            value["output"] = output;
        }
        value
    }
}

/// What a wait keeps of the turn it watches (`TurnWatch`).
struct Watch {
    step: String,
    thread: ThreadId,
    turn: String,
    /// The linked environment the turn is in; `None` for this one.
    environment: Option<String>,
    started_at: Option<i64>,
    timeout_ms: Option<i64>,
    quiet_ms: Option<i64>,
    owes_output: bool,
    pauses: bool,
}

impl Watch {
    fn of(json: &str) -> Option<Self> {
        let watch = talia_json::parse(json).ok()?;
        let watch = watch.get("agent")?;
        let turn = &watch["turn"];
        let millis = |value: &Value| {
            value.as_f64().map(|millis| {
                #[allow(clippy::cast_possible_truncation)]
                let millis = millis as i64;
                millis
            })
        };
        Some(Self {
            step: watch["step"].as_str()?.to_owned(),
            thread: ThreadId::new(turn["threadId"].as_str()?).ok()?,
            turn: turn["turnId"].as_str()?.to_owned(),
            environment: turn["environment"].as_str().map(str::to_owned),
            started_at: millis(&watch["startedAt"]),
            timeout_ms: millis(&watch["timeoutMs"]),
            quiet_ms: millis(&watch["quietMs"]),
            owes_output: watch["owesOutput"] == true,
            pauses: watch["onFailure"] != "return",
        })
    }
}

/// The looks in a row at a linked turn that may fail before a step that returns
/// its failure gives the turn up. Each is one round of the link's own tries.
const LOST_READS: u32 = 4;

/// How long the thread of a turn that owes its result has been let be.
#[derive(Default)]
struct Quiet {
    run: String,
    until: Option<i64>,
    /// The newest turn already seen to end without the result, so it does not
    /// start the wait again.
    since: Option<u64>,
}

fn take(fields: &mut Map<String, Value>, name: &str) -> Value {
    fields.remove(name).unwrap_or(Value::Null)
}

fn text(value: &Value) -> String {
    value.as_str().unwrap_or_default().to_owned()
}

fn is_over(status: RunStatus) -> bool {
    matches!(
        status,
        RunStatus::Completed
            | RunStatus::Failed
            | RunStatus::Cancelled
            | RunStatus::Interrupted
            | RunStatus::RolledBack
    )
}

/// The id a turn's command, message and thread take from the step's key.
fn id_of(key: &str) -> String {
    let digest = Sha256::digest(key.as_bytes());
    let hex: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
    format!("workflow:{hex}")
}

/// `Duration.format`
fn duration_text(millis: i64) -> String {
    let millis = millis.max(0);
    let parts = [
        (millis / 86_400_000, "d"),
        (millis / 3_600_000 % 24, "h"),
        (millis / 60_000 % 60, "m"),
        (millis / 1_000 % 60, "s"),
        (millis % 1_000, "ms"),
    ];
    let said: Vec<String> = parts
        .iter()
        .filter(|(count, _)| *count > 0)
        .map(|(count, unit)| format!("{count}{unit}"))
        .collect();
    if said.is_empty() {
        "0".to_owned()
    } else {
        said.join(" ")
    }
}

pub(crate) fn is_project_path(project: &str) -> bool {
    let drive = project.as_bytes();
    project.starts_with('/')
        || (drive.len() > 2
            && drive[0].is_ascii_alphabetic()
            && drive[1] == b':'
            && matches!(drive[2], b'/' | b'\\'))
}

impl Agents {
    async fn dispatch(&self, command: Value) -> Result<Dispatched, String> {
        let command: ClientCommand =
            serde_json::from_value(command).map_err(|error| error.to_string())?;
        self.dispatcher
            .dispatch(command.into(), DispatchOptions::default())
            .await
            .map_err(|error| error.to_string())
    }

    async fn records(
        &self,
        thread: &ThreadId,
        fields: &[RecordField],
        filter: RecordFilter,
    ) -> Result<ThreadRecords, String> {
        self.reads
            .thread_records(thread, fields, filter)
            .await
            .map_err(|error| error.to_string())
    }

    async fn runs(&self, thread: &ThreadId) -> Result<Vec<Run>, String> {
        let records = self
            .records(thread, &[RecordField::Runs], RecordFilter::default())
            .await?;
        Ok(records.runs)
    }

    /// The run that answers the message a step sent.
    async fn turn_of(&self, thread: &ThreadId, message: &str) -> Result<String, String> {
        let runs = self
            .runs(thread)
            .await
            .map_err(|error| format!("Could not read the thread: {error}"))?;
        runs.iter()
            .find(|run| run.user_message_id.as_str() == message)
            .map(|run| run.id.to_string())
            .ok_or_else(|| format!("Thread {thread} started without a turn for its first message."))
    }

    /// Sends the prompt to a thread that is there, to run after what it does.
    async fn send(&self, id: &str, asked: &Asked) -> Result<(String, String), String> {
        if ["workspace", "runtimeMode", "interactionMode"]
            .iter()
            .any(|key| !asked.fields[*key].is_null())
        {
            return Err(LAUNCH_ON_CONTINUE.to_owned());
        }
        let named = text(&asked.fields["thread"]);
        let missing = || format!("Thread {named} no longer exists, so it cannot be continued.");
        let thread = ThreadId::new(named.as_str()).map_err(|_| missing())?;
        let found = self
            .reads
            .find_thread(&thread)
            .await
            .map_err(|error| format!("Could not read the thread to continue: {error}"))?;
        let Some(found) = found.filter(|thread| thread.deleted_at.is_none()) else {
            return Err(missing());
        };
        // Turn start would fail on its own after the send; a replay keeps its
        // answer. A compaction needs no workspace.
        let prompt = asked.fields["prompt"].as_str().unwrap_or_default();
        if !talia_rules::is_compaction_command(prompt, &[])
            && let Some(worktrees) = &self.worktrees
            && let Err(error) = worktrees.restore(&found).await
        {
            let runs = self.runs(&thread).await?;
            if !runs.iter().any(|run| run.user_message_id.as_str() == id) {
                return Err(format!("Could not send to the thread: {error}"));
            }
        }
        let mut command = json!({
            "type": "message.dispatch",
            "commandId": id,
            "threadId": thread,
            "messageId": id,
            "text": asked.fields["prompt"],
            "attachments": [],
            "dispatchMode": { "type": "queue_after_active" },
            "explicitQueue": true,
            "createdBy": "system",
            "creationSource": "server",
        });
        if !asked.fields["outputSchema"].is_null() {
            command["outputSchema"] = asked.fields["outputSchema"].clone();
        }
        self.dispatch(command)
            .await
            .map_err(|error| format!("Could not send to the thread: {error}"))?;
        let turn = self.turn_of(&thread, id).await?;
        Ok((thread.to_string(), turn))
    }

    fn there<'a>(&'a self, env: &'a Env, environment: &'a str) -> Result<There<'a>, String> {
        let links = self.linked.as_ref();
        let links = links.ok_or("This server has no linked environments.")?;
        Ok(There {
            links,
            env,
            environment,
        })
    }

    /// A step's turn in a linked environment: a thread of its own there, or one
    /// continued.
    async fn start_there(
        &self,
        env: &Env,
        environment: &str,
        id: &str,
        asked: &Asked,
    ) -> Result<(String, String), String> {
        let there = self.there(env, environment)?;
        let fields = &asked.fields;
        if let Some(thread) = fields["thread"].as_str() {
            if ["workspace", "runtimeMode", "interactionMode"]
                .iter()
                .any(|key| !fields[*key].is_null())
            {
                return Err(LAUNCH_ON_CONTINUE.to_owned());
            }
            return there
                .send(thread, &fields["prompt"], &fields["outputSchema"], id)
                .await;
        }
        let origin = json!({
            "environmentId": self.environment,
            "runId": asked.run_id,
            "workflow": fields["workflow"],
            "step": asked.step,
        });
        there.launch(fields, origin, id).await
    }

    async fn look_there(
        &self,
        env: &Env,
        environment: &str,
        watch: &Watch,
        quiet_ms: Option<i64>,
    ) -> Result<Ended, Unread> {
        let there = self.there(env, environment).map_err(Unread::here)?;
        let thread = watch.thread.as_str();
        let ended = there.result(thread, &watch.turn, quiet_ms).await?;
        Ok(Ended {
            ending: ended.ending,
            detail: ended.detail,
            reply: ended.reply,
            output: ended.output,
        })
    }

    /// Stops the turn a step started, wherever it is.
    async fn interrupt_at(
        &self,
        env: &Env,
        environment: Option<&str>,
        thread: &ThreadId,
        turn: &str,
        tries: Tries,
    ) -> Result<bool, Unstopped> {
        let again = |reason| Unstopped {
            reason,
            is_final: false,
        };
        match environment {
            None => {
                let stopped = self.interrupt(thread, turn, env.clock.now_millis()).await;
                stopped.map_err(again)
            }
            Some(environment) => {
                let there = self.there(env, environment).map_err(again)?;
                there.interrupt(thread.as_str(), turn, tries).await
            }
        }
    }

    /// Starts a thread of the step's own.
    async fn launch(
        &self,
        engine: &Engine,
        id: &str,
        asked: &Asked,
    ) -> Result<(String, String), String> {
        let fields = &asked.fields;
        let named = text(&fields["project"]);
        if named.is_empty() {
            return Err(
                "An agent step needs a `project` to start in, or a `thread` to continue."
                    .to_owned(),
            );
        }
        let projects = self
            .projects
            .list()
            .await
            .map_err(|error| format!("Could not read the project: {error}"))?;
        let project = if is_project_path(&named) {
            projects
                .iter()
                .find(|project| project.workspace_root.as_str() == named)
                .ok_or_else(|| format!("No project is registered at {named}."))?
        } else {
            projects
                .iter()
                .find(|project| project.id.as_str() == named)
                .ok_or_else(|| format!("Project {named} was not found."))?
        };
        let id_of_project = project.id.as_str();
        let settings = engine.settings.as_ref().map(|settings| settings.current());
        let settings = settings.ok_or("Could not read settings.")?;
        let own = settings.project_settings_overrides.get(id_of_project);
        // What the project's row holds applies until it is folded into the settings.
        let row = (!settings.project_settings_folded).then_some(project);
        let selection = match &fields["model"] {
            Value::Null => {
                let chosen = own
                    .and_then(|own| own.default_model_selection.clone())
                    .or_else(|| row?.default_model_selection.clone().map(Some))
                    .filter(|selection| {
                        selection.as_ref().is_none_or(|chosen| {
                            talia_rules::project_model_offered(&settings, id_of_project, chosen)
                        })
                    })
                    .unwrap_or_else(|| settings.default_model_selection.clone());
                chosen.map(|chosen| match &self.providers {
                    Some(providers) => talia_rules::model_with_room(
                        &settings,
                        id_of_project,
                        &providers.current(),
                        engine.env.clock.now_millis(),
                        chosen,
                    ),
                    None => chosen,
                })
            }
            model => Some(
                serde_json::from_value(model.clone())
                    .map_err(|error| format!("The model is not one: {error}"))?,
            ),
        };
        let selection = selection.ok_or_else(|| {
            format!("Project {named} has no default model. Give the agent step a `model`.")
        })?;
        let runtime = match &fields["runtimeMode"] {
            Value::Null => json!(
                own.and_then(|own| own.default_runtime_mode)
                    .unwrap_or(settings.default_runtime_mode)
            ),
            asked => asked.clone(),
        };
        let interaction = match &fields["interactionMode"] {
            Value::Null => json!("default"),
            asked => asked.clone(),
        };
        let workspace = match &fields["workspace"] {
            Value::Null => json!({ "type": "root" }),
            asked => asked.clone(),
        };
        let message = json!({ "messageId": id, "text": fields["prompt"], "attachments": [] });
        let input = json!({
            "commandId": id,
            "threadId": id,
            "projectId": id_of_project,
            "title": fields["title"],
            "modelSelection": selection,
            "runtimeMode": runtime,
            "interactionMode": interaction,
            "workspaceStrategy": workspace,
            "initialMessage": message,
            "createdBy": "system",
            "creationSource": "server",
        });
        let input = serde_json::from_value(input)
            .map_err(|error| format!("Could not start the thread: {error}"))?;
        let schema = &fields["outputSchema"];
        let thread = self
            .launches
            .launch_for_workflow(WorkflowLaunch {
                input,
                output_schema: (!schema.is_null()).then(|| schema.clone()),
                origin: json!({
                    "environmentId": self.environment,
                    "runId": asked.run_id,
                    "workflow": fields["workflow"],
                    "step": asked.step,
                }),
            })
            .await
            .map_err(|error| format!("Could not start the thread: {error}"))?;
        let turn = self.turn_of(&thread, id).await?;
        Ok((thread.to_string(), turn))
    }

    /// Stops the turn a step started, and no other: what a person sent in the
    /// thread later goes on. `false` when it had ended.
    async fn interrupt(&self, thread: &ThreadId, turn: &str, now: i64) -> Result<bool, String> {
        let unread = |error: String| format!("Could not read the thread: {error}");
        let found = self
            .reads
            .find_thread(thread)
            .await
            .map_err(|error| unread(error.to_string()))?;
        if found.is_none() {
            return Ok(false);
        }
        let runs = self.runs(thread).await.map_err(unread)?;
        let Some(run) = runs.iter().find(|run| run.id.as_str() == turn) else {
            return Ok(false);
        };
        let current = talia_rules::latest_restart_continuation(&runs, run);
        let command_id = format!("workflow:interrupt:{thread}:{turn}:{now}");
        let command = if current.status == RunStatus::Queued {
            json!({
                "type": "queued-run.cancel",
                "commandId": command_id,
                "threadId": thread,
                "runId": current.id,
            })
        } else {
            let active = runs.iter().filter(|run| talia_rules::is_active_run(run));
            if active.max_by_key(|run| run.ordinal).map(|run| &run.id) != Some(&current.id) {
                // It is over, or a restart cut it and has yet to go on with it.
                if self.goes_on(current, now).await? {
                    return Err("The turn is being restarted.".to_owned());
                }
                return Ok(false);
            }
            json!({
                "type": "run.interrupt",
                "commandId": command_id,
                "threadId": thread,
                "runId": current.id,
                "reason": STOPPED_FOR,
            })
        };
        self.dispatch(command)
            .await
            .map_err(|error| format!("Could not stop the thread: {error}"))?;
        Ok(true)
    }

    /// Whether a restart cut the run and the server has yet to go on with it,
    /// also by a try that failed and will be made again.
    async fn goes_on(&self, run: &Run, now: i64) -> Result<bool, String> {
        if !is_over(run.status) {
            return Ok(false);
        }
        let unread = |error: ReadError| format!("Could not read the thread: {error}");
        let effect = format!("effect:restart-continuation:{}", run.id);
        if self
            .reads
            .effect_is_unsettled(&effect)
            .await
            .map_err(unread)?
        {
            return Ok(true);
        }
        // The next try is stored a moment after its run failed
        // (`Orchestrator.ts:19915-19925`). Nothing is owed for one that has been
        // failed for long (`restartBlocksAutoSettlement`).
        let recent = run.completed_at.is_some_and(|ended| {
            (now - ended.epoch_millis()).abs() < talia_rules::QUEUED_TURN_START_GRACE_MS
        });
        let failed_try =
            run.status == RunStatus::Failed && talia_rules::continued_run(run).is_some();
        if !failed_try || !recent {
            return Ok(false);
        }
        let stored = self.reads.stored_effect(&effect).await.map_err(unread)?;
        if stored.is_some() {
            return Ok(false);
        }
        let filter = RecordFilter {
            turn_item_types: Some(vec!["error", "run_interrupt_request"]),
            turn_item_run_ids: Some(vec![Some(run.id.clone())]),
            ..RecordFilter::default()
        };
        let fields = [
            RecordField::Runs,
            RecordField::ProviderTurns,
            RecordField::TurnItems,
        ];
        let read = self.reads.thread_records(&run.thread_id, &fields, filter);
        let records = read.await.map_err(unread)?;
        let stopped = records.turn_items.iter().any(|item| {
            matches!(item, TurnItem::RunInterruptRequest(_))
                && item.status() != TurnItemStatus::Cancelled
        });
        Ok(!stopped && talia_rules::continuation_start_retry(&records, run).is_some())
    }

    /// How the turn ended, or `None` while there is still something to wait
    /// for.
    async fn look(
        &self,
        watch: &Watch,
        quiet_ms: Option<i64>,
        quiet: &mut Quiet,
        now: i64,
    ) -> Result<Option<Ended>, String> {
        let thread = &watch.thread;
        let found = self
            .reads
            .find_thread(thread)
            .await
            .map_err(|error| format!("Could not read the thread: {error}"))?;
        if found.is_none() {
            return Err(format!("Thread {thread} no longer exists."));
        }
        let runs = self
            .runs(thread)
            .await
            .map_err(|error| format!("Could not wait for the turn: {error}"))?;
        let run = runs
            .iter()
            .find(|run| run.id.as_str() == watch.turn)
            .ok_or_else(|| {
                format!(
                    "Could not wait for the turn: Run {} does not belong to thread {thread}.",
                    watch.turn
                )
            })?;
        let run = talia_rules::latest_restart_continuation(&runs, run);
        if !is_over(run.status) || self.goes_on(run, now).await? {
            return Ok(None);
        }
        let stored = talia_contracts::stored::to_value(run).unwrap_or_default();
        let output = stored.get("output").and_then(|output| output.get("value"));
        // The agent may have ended its turn to wait for something that will wake it.
        if let Some(quiet_ms) = quiet_ms
            && run.status == RunStatus::Completed
            && !stored["outputSchema"].is_null()
            && output.is_none()
        {
            if quiet.until.is_none() || quiet.run != run.id.as_str() {
                quiet.run = run.id.to_string();
                quiet.until = Some(now.saturating_add(quiet_ms));
            }
            if quiet.until.is_some_and(|until| now < until) {
                return Ok(None);
            }
            // Quiet is counted from the thread's last turn, so one under way is
            // waited out first.
            let latest = talia_rules::latest_unheld_run(&runs);
            if let Some(latest) = latest.filter(|latest| latest.id != run.id) {
                if !is_over(latest.status) {
                    return Ok(None);
                }
                if quiet.since.is_none_or(|since| latest.ordinal > since) {
                    quiet.since = Some(latest.ordinal);
                    quiet.until = Some(now.saturating_add(quiet_ms));
                    return Ok(None);
                }
            }
        }
        if run.status != RunStatus::Completed {
            // Interrupted or cancelled is someone stopping it; the rest is the
            // turn dying.
            let ending = if run.status == RunStatus::Failed {
                "failed"
            } else {
                "stopped"
            };
            let filter = RecordFilter {
                turn_item_run_id: Some(run.id.clone()),
                turn_item_types: Some(vec!["error"]),
                ..RecordFilter::default()
            };
            let records = self
                .records(thread, &[RecordField::TurnItems], filter)
                .await;
            let error = records.ok().and_then(|records| {
                records.turn_items.iter().rev().find_map(|item| match item {
                    TurnItem::Error(item) => Some(item.failure.message.to_string()),
                    _ => None,
                })
            });
            let status = json!(run.status);
            let status = status.as_str().unwrap_or_default();
            let detail = match error.filter(|error| !error.is_empty()) {
                Some(error) => format!("{status}: {error}"),
                None => status.to_owned(),
            };
            return Ok(Some(Ended::without_reply(ending, detail)));
        }
        let filter = RecordFilter {
            message_roles: Some(vec!["assistant"]),
            message_run_ids: Some(vec![run.id.clone()]),
            turn_item_run_id: Some(run.id.clone()),
            turn_item_types: Some(talia_cmd_delegation::REPLY_ITEM_TYPES.to_vec()),
            provider_turn_attempt_ids: Some(run.active_attempt_id.iter().cloned().collect()),
            ..RecordFilter::default()
        };
        let fields = [
            RecordField::Messages,
            RecordField::TurnItems,
            RecordField::ProviderTurns,
        ];
        let records = self
            .records(thread, &fields, filter)
            .await
            .map_err(|error| format!("Could not read the turn's reply: {error}"))?;
        Ok(Some(Ended {
            ending: "completed",
            detail: String::new(),
            reply: talia_cmd_delegation::reply_of_run(&records, run),
            output: output.cloned(),
        }))
    }
}

/// What a step asks to have started (`agent.start`).
struct Asked {
    run_id: String,
    step: String,
    fields: Value,
}

impl Engine {
    /// The operations of the agent step's body.
    pub(crate) async fn agent_call(
        self: &Arc<Self>,
        run_id: &str,
        op: &str,
        fields: &mut Map<String, Value>,
    ) -> Option<Answer> {
        Some(match op {
            "agent.start" => self.agent_start(run_id, fields).await,
            "agent.await" => self.agent_await(run_id, fields).await,
            "agent.stop" => self.agent_stop(run_id, fields).await,
            "agent.begin" | "agent.done" | "agent.failed" | "agent.once" => self
                .agent_note(run_id, op, fields)
                .await
                .map_err(|error| error.to_string()),
            _ => return None,
        })
    }

    /// What the body says of its agent step.
    async fn agent_note(
        &self,
        run_id: &str,
        op: &str,
        fields: &mut Map<String, Value>,
    ) -> talia_store::Result<Value> {
        let name = text(&take(fields, "name"));
        let action = text(&take(fields, "action"));
        match op {
            "agent.begin" => {
                self.write(run_id, move |run| run.step_started(&name, "agent"))
                    .await?;
                Ok(Value::Null)
            }
            "agent.done" => {
                let value = take(fields, "value");
                let said = take(fields, "said");
                self.write(run_id, move |run| {
                    run.step_ended(&name, "completed", None)?;
                    run.step_result(&name, &value)?;
                    if let Some(said) = said.as_str() {
                        run.step_said(&name, said)?;
                    }
                    run.resumed()?;
                    run.journal(&action, &Value::Null)
                })
                .await?;
                Ok(Value::Null)
            }
            "agent.failed" => {
                let reason = text(&take(fields, "reason"));
                self.write(run_id, move |run| {
                    run.step_ended(&name, "failed", Some(&reason))?;
                    run.resumed()?;
                    run.journal(&action, &Value::Null)
                })
                .await?;
                Ok(Value::Null)
            }
            // Pauses the run the first time it is reached; resuming the run
            // reaches it again, and goes on.
            _ => {
                let mark = text(&take(fields, "mark"));
                let reason = text(&take(fields, "reason"));
                let paused = self
                    .write(run_id, move |run| {
                        if run.mark(&mark)? > 1 {
                            run.journal(&action, &Value::Null)?;
                            return Ok(false);
                        }
                        run.step_ended(&name, "failed", Some(&reason))?;
                        run.paused(&format!("{name}: {reason}"), Some(true))?;
                        Ok(true)
                    })
                    .await?;
                Ok(json!({ "paused": paused }))
            }
        }
    }

    async fn agent_start(
        self: &Arc<Self>,
        run_id: &str,
        fields: &mut Map<String, Value>,
    ) -> Answer {
        let failed = |error: talia_store::Error| error.to_string();
        let action = text(&take(fields, "action"));
        let step = text(&take(fields, "name"));
        let key = text(&take(fields, "key"));
        let asked = Asked {
            run_id: run_id.to_owned(),
            step: step.clone(),
            fields: Value::Object(std::mem::take(fields)),
        };
        // Counted before the run is looked at: a cancel from here on leaves the
        // step open for its turn.
        *locked(&self.turns)
            .starting
            .entry(run_id.to_owned())
            .or_default() += 1;
        let starting = Starting {
            engine: self,
            run_id,
        };
        let row = self.row(run_id).await.map_err(failed)?;
        if row.is_none_or(|row| row.ended_at.is_some()) {
            return Err("The run has ended.".to_owned());
        }
        let id = id_of(&format!("{run_id}/{step}/{key}"));
        let mut elsewhere = None;
        let started = match &self.agents {
            None => Err("This server has no agents to start.".to_owned()),
            Some(agents) => {
                let environment = text(&asked.fields["environment"]);
                if !environment.is_empty() && environment != agents.environment {
                    elsewhere = Some(environment);
                }
                match &elsewhere {
                    Some(there) => agents.start_there(&self.env, there, &id, &asked).await,
                    None if asked.fields["thread"].is_null() => {
                        agents.launch(self, &id, &asked).await
                    }
                    None => agents.send(&id, &asked).await,
                }
            }
        };
        let (turn, thread) = match started {
            Ok((thread, turn)) => {
                let mut started = json!({
                    "threadId": thread,
                    "turnId": turn,
                    "startedAt": self.env.clock.now_millis(),
                });
                if let Some(environment) = &elsewhere {
                    started["environment"] = environment.as_str().into();
                }
                (started, Some((thread, turn)))
            }
            // For a step that takes failure as an answer, this is one.
            Err(reason) if asked.fields["onFailure"] == "return" => (
                json!({ "threadId": "", "turnId": "", "failed": reason }),
                None,
            ),
            Err(reason) => return Ok(json!({ "failed": reason })),
        };
        let issue = &asked.fields["issue"];
        if let Some((thread, _)) = &thread
            && elsewhere.is_none()
            && !issue.is_null()
        {
            self.show_issue(run_id, &step, thread.clone(), issue.clone());
        }
        let journaled = turn.clone();
        self.write(run_id, move |run| {
            if let Some((thread, turn)) = &thread {
                run.step_thread(&step, thread, elsewhere.as_deref(), turn)?;
            }
            // A run that ended meanwhile has no replay.
            if run.unfinished()? {
                run.journal(&action, &journaled)?;
            }
            Ok(())
        })
        .await
        .map_err(failed)?;
        drop(starting);
        // Cancelled while it started.
        let row = self.row(run_id).await.map_err(failed)?;
        if row.is_some_and(|row| row.status == "cancelled") {
            let engine = self.clone();
            let id = run_id.to_owned();
            tokio::spawn(async move {
                if let Err(error) = engine.stop_turns(&id).await {
                    tracing::warn!(run = id, %error, "a cancelled run's agent was not stopped");
                }
            });
        }
        Ok(turn)
    }

    /// Waits for the turn the step started. The watch is a wait that only the
    /// server ends.
    async fn agent_await(
        self: &Arc<Self>,
        run_id: &str,
        fields: &mut Map<String, Value>,
    ) -> Answer {
        let failed = |error: talia_store::Error| error.to_string();
        let action = text(&take(fields, "action"));
        let step = text(&take(fields, "name"));
        let watch = talia_json::stringify(&json!({ "agent": take(fields, "watch") }));
        let mut over = self
            .pass_over(run_id)
            .ok_or_else(|| "The pass over this run has ended.".to_owned())?;
        let mut changes = self.changes.subscribe();
        let row = self.row(run_id).await.map_err(failed)?;
        let tag = row.map(|row| row.engine_tag).unwrap_or_default();
        let open = Open {
            name: action.clone(),
            token: token(&tag, run_id, &action),
            key: None,
            // Nothing a person or a signal sends fits it.
            schema_json: r#"{"not":{}}"#.to_owned(),
            request_json: None,
            deadline: None,
        };
        self.write(run_id, move |run| {
            if run.wait_opened(&open)? {
                run.wait_watches(&open.name, &watch)?;
                run.status("waiting", &format!("agent {step}"))
            } else {
                run.resumed()
            }
        })
        .await
        .map_err(failed)?;
        self.watch(run_id, &action);
        loop {
            let (id, name) = (run_id.to_owned(), action.clone());
            let wait = self
                .store
                .read(move |conn| store::wait(conn, &id, &name))
                .await
                .map_err(failed)?;
            if let Some(woke) = wait.and_then(|wait| wait.woke_json) {
                let value = talia_json::parse(&woke).unwrap_or(Value::Null)["value"].take();
                let (name, kept) = (action.clone(), value.clone());
                self.write(run_id, move |run| {
                    run.wait_closed(&name)?;
                    run.journal(&name, &kept)
                })
                .await
                .map_err(failed)?;
                return Ok(value);
            }
            loop {
                tokio::select! {
                    changed = changes.recv() => match changed {
                        Ok(changed) if changed != run_id => {}
                        _ => break,
                    },
                    // Nothing is ever sent: it ends when the pass lets go of it.
                    _ = over.changed() => {
                        return Err("The pass over this run has ended.".to_owned());
                    }
                }
            }
        }
    }

    /// Stops the turn that died, so no other does its work beside it.
    async fn agent_stop(&self, run_id: &str, fields: &mut Map<String, Value>) -> Answer {
        let failed = |error: talia_store::Error| error.to_string();
        let action = text(&take(fields, "action"));
        let turn = text(&take(fields, "turnId"));
        let returns = take(fields, "onFailure") == "return";
        let thread = ThreadId::new(text(&take(fields, "threadId"))).ok();
        let environment = take(fields, "environment");
        let environment = environment.as_str();
        let mut stopped = Ok(false);
        if let (Some(agents), Some(thread)) = (&self.agents, thread) {
            for _ in 0..3 {
                stopped = agents
                    .interrupt_at(&self.env, environment, &thread, &turn, Tries::Again)
                    .await
                    .map_err(|unstopped| unstopped.reason);
                if stopped.is_ok() {
                    break;
                }
            }
        }
        let stopped = match stopped {
            Ok(_) => true,
            Err(_) if returns => false,
            Err(reason) => return Ok(json!({ "failed": reason })),
        };
        self.write(run_id, move |run| run.journal(&action, &stopped.into()))
            .await
            .map_err(failed)?;
        Ok(json!({ "stopped": stopped }))
    }

    // ---- the watch

    /// Sees the turn of the wait `name` to its end, unless something does.
    fn watch(self: &Arc<Self>, run_id: &str, name: &str) {
        let key = (run_id.to_owned(), name.to_owned());
        let mut turns = locked(&self.turns);
        if self.is_closed() || turns.watching.contains_key(&key) {
            return;
        }
        let engine = self.clone();
        let watched = key.clone();
        // It takes the lock before it lets go of its place, so after this.
        let task = tokio::spawn(async move {
            let (run_id, name) = &watched;
            if let Err(error) = engine.settle(run_id, name).await {
                tracing::warn!(run = run_id, wait = name, %error,
                    "a workflow could not see an agent's turn through");
            }
            locked(&engine.turns).watching.remove(&watched);
        });
        turns.watching.insert(key, task.abort_handle());
    }

    /// Watches every turn a run still waits for, as after a restart.
    pub(crate) async fn watch_turns(self: &Arc<Self>) -> Result<(), RunError> {
        for (run_id, name) in self.store.read(store::watched).await? {
            self.watch(&run_id, &name);
        }
        Ok(())
    }

    /// Shows on an agent's thread the issue its job is about (`showIssue`). A
    /// slow or unreachable tracker must not hold the step up or cost it its
    /// agent, so this goes beside it and only warns.
    fn show_issue(self: &Arc<Self>, run_id: &str, step: &str, thread: String, issue: Value) {
        let engine = Arc::clone(self);
        let (run_id, step) = (run_id.to_owned(), step.to_owned());
        tokio::spawn(async move {
            let link = engine.link_issue(&run_id, &step, &thread, issue);
            let limit = engine.env.clock.sleep(ISSUE_LINK_TIMEOUT);
            let linked = tokio::select! {
                linked = link => linked,
                () = limit => Err("The tracker did not answer in time.".to_owned()),
            };
            if let Err(error) = linked {
                tracing::warn!(thread, %error, "a workflow agent's thread was not linked to its issue");
            }
        });
    }

    async fn link_issue(
        &self,
        run_id: &str,
        step: &str,
        thread: &str,
        issue: Value,
    ) -> Result<(), String> {
        let (Some(forge), Some(agents)) = (&self.forge, &self.agents) else {
            return Ok(());
        };
        let mut touched = None;
        let read = json!({ "address": issue });
        let detail = forge.call("issues.read", &read, &mut touched).await;
        let detail = detail.map_err(|refused| refused.to_string())?;
        self.touched(run_id, step, touched).await;
        let uuid = self.env.uuids.v4();
        let mut command = json!({
            "type": "thread.issue.link",
            "commandId": format!("server:thread-issue-link:{thread}:{uuid}"),
            "threadId": thread,
            "source": "agent",
        });
        for field in [
            "projectId",
            "tracker",
            "host",
            "scope",
            "key",
            "url",
            "displayKey",
            "title",
        ] {
            if !detail[field].is_null() {
                command[field] = detail[field].clone();
            }
        }
        agents.dispatch(command).await.map(|_| ())
    }

    /// Keeps against the step the pull requests its agent's thread linked while
    /// it worked (`noteLinked`).
    async fn note_linked(&self, run_id: &str, agents: &Agents, watch: &Watch) {
        let Ok(Some(thread)) = agents.reads.find_thread(&watch.thread).await else {
            return;
        };
        let links = talia_fold::pull_request_links(&thread);
        let project = thread.project_id.to_string();
        for reference in references::linked(&project, &links, watch.started_at) {
            self.touched(run_id, &watch.step, Some(reference)).await;
        }
    }

    /// The turn's result given to its wait, or its thread stopped when the
    /// step's time is up. Ends without one when the wait is gone.
    async fn settle(self: &Arc<Self>, run_id: &str, name: &str) -> talia_store::Result<()> {
        let mut quiet = Quiet::default();
        let mut lost_reads = 0;
        loop {
            let (id, wait_name) = (run_id.to_owned(), name.to_owned());
            let (row, wait) = self
                .store
                .read(move |conn| -> talia_store::Result<_> {
                    Ok((store::run(conn, &id)?, store::wait(conn, &id, &wait_name)?))
                })
                .await?;
            if row.is_none_or(|row| row.ended_at.is_some()) {
                return Ok(());
            }
            let Some(wait) = wait.filter(|wait| wait.woke_json.is_none()) else {
                return Ok(());
            };
            let Some(watch) = wait.watch_json.as_deref().and_then(Watch::of) else {
                return Ok(());
            };
            let Some(agents) = self.agents.clone() else {
                return Ok(());
            };
            if let Some(end) = self
                .settled(&agents, &watch, &mut quiet, &mut lost_reads)
                .await
            {
                if watch.environment.is_none() {
                    self.note_linked(run_id, &agents, &watch).await;
                }
                let woke = json!({ "expired": false, "value": end });
                let name = name.to_owned();
                self.write(run_id, move |run| run.wait_claimed(&name, &woke))
                    .await?;
                return Ok(());
            }
            tracing::trace!(step = watch.step, "a turn is still at work");
            self.env.clock.sleep(POLL).await;
        }
    }

    /// One look at the turn: `TurnEnd`, or `None` while it goes on.
    /// `lost_reads` counts the looks in a row that did not reach its machine.
    async fn settled(
        &self,
        agents: &Agents,
        watch: &Watch,
        quiet: &mut Quiet,
        lost_reads: &mut u32,
    ) -> Option<Value> {
        let now = self.env.clock.now_millis();
        let late = watch
            .started_at
            .zip(watch.timeout_ms)
            .filter(|(started, limit)| now >= started.saturating_add(*limit));
        let looked = match late {
            Some((_, limit)) => self.stop_late(agents, watch, limit).await.map(Some),
            None => match &watch.environment {
                None => {
                    let looked = agents.look(watch, watch.quiet_ms, quiet, now).await;
                    looked.map_err(Unread::here)
                }
                Some(environment) => {
                    // One long wait, left when the step's time is up so that
                    // the next look finds it late.
                    let left = watch
                        .started_at
                        .zip(watch.timeout_ms)
                        .map(|(started, limit)| started.saturating_add(limit) - now);
                    let time_up = async {
                        match left.and_then(|left| u64::try_from(left).ok()) {
                            Some(left) => self.env.clock.sleep(Duration::from_millis(left)).await,
                            None => std::future::pending().await,
                        }
                    };
                    tokio::select! {
                        ended = agents.look_there(&self.env, environment, watch, watch.quiet_ms) => {
                            ended.map(Some)
                        }
                        () = time_up => Ok(None),
                    }
                }
            },
        };
        match looked {
            Ok(ended) => ended.map(|ended| json!({ "result": ended.json() })),
            Err(unread) if watch.pauses => Some(json!({ "lost": unread.reason })),
            // It says nothing about the turn, which may work on. Neither is it
            // stopped then: that would stop a healthy one once the link is back,
            // and `failed` would start another to do its work again.
            Err(unread) if !unread.is_final => {
                *lost_reads = if unread.reached { 1 } else { *lost_reads + 1 };
                (*lost_reads >= LOST_READS).then(|| {
                    let detail = format!("{}; its turn may still be running", unread.reason);
                    json!({ "result": Ended::without_reply("unreadable", detail).json() })
                })
            }
            Err(unread) => {
                Some(json!({ "result": Ended::without_reply("failed", unread.reason).json() }))
            }
        }
    }

    /// The step's time is up: its turn is stopped, and what it left if it had
    /// ended is read.
    async fn stop_late(&self, agents: &Agents, watch: &Watch, limit: i64) -> Result<Ended, Unread> {
        let mut stopped = Ok(false);
        for _ in 0..3 {
            let environment = watch.environment.as_deref();
            stopped = agents
                .interrupt_at(
                    &self.env,
                    environment,
                    &watch.thread,
                    &watch.turn,
                    Tries::Again,
                )
                .await
                .map_err(|unstopped| unstopped.reason);
            if stopped.is_ok() {
                break;
            }
        }
        // A stop that still fails pauses the run, so resuming tries it again.
        // A step that returns its failure says the turn may still be running.
        let stopped = match stopped {
            Ok(stopped) => Some(stopped),
            Err(error) if watch.pauses => return Err(Unread::here(error)),
            Err(_) => None,
        };
        let late = format!("it was not done after {}", duration_text(limit));
        if stopped == Some(false) {
            let mut quiet = Quiet::default();
            let now = self.env.clock.now_millis();
            let look = async {
                match &watch.environment {
                    None => {
                        let looked = agents.look(watch, None, &mut quiet, now).await;
                        looked.map_err(Unread::here)
                    }
                    Some(environment) => agents
                        .look_there(&self.env, environment, watch, None)
                        .await
                        .map(Some),
                }
            };
            let read = tokio::select! {
                read = look => Some(read),
                () = self.env.clock.sleep(ENDED_READ) => None,
            };
            if let Some(Some(ended)) = read.transpose()? {
                if ended.ending != "completed" || !watch.owes_output || ended.output.is_some() {
                    return Ok(ended);
                }
                // Stopping the later turn it may answer from could stop someone
                // else's.
                return Ok(Ended::without_reply(
                    "stopped",
                    format!(
                        "{late}: its turn ended without its result, and the agent may still be \
                         at work on its thread"
                    ),
                ));
            }
        }
        let unstopped = if stopped == Some(true) {
            ""
        } else {
            ", and its turn could not be stopped"
        };
        Ok(Ended::without_reply(
            "stopped",
            format!("{late}{unstopped}"),
        ))
    }

    // ---- what a cancel stops

    /// Stops the turns of a cancelled run's agent steps and closes its steps.
    /// Each is asked once, `STOP_CONCURRENCY` at a time; the loop of
    /// [`Engine::recover_cancels`] asks again for what is left.
    pub(crate) async fn stop_turns(&self, run_id: &str) -> talia_store::Result<()> {
        // A start under way can still record its turn after the run is cancelled.
        let idle_before = !locked(&self.turns).starting.contains_key(run_id);
        let id = run_id.to_owned();
        let running = self
            .store
            .read(move |conn| store::running_threads(conn, &id))
            .await?;
        let stopped: Vec<_> = match &self.agents {
            Some(agents) => {
                futures_util::stream::iter(running)
                    .map(|(step, thread, turn, environment)| async move {
                        let id = ThreadId::new(thread.as_str()).ok();
                        let done = match id {
                            Some(id) => {
                                let turn = turn.as_deref().unwrap_or_default();
                                let environment = environment.as_deref();
                                let stop = agents.interrupt_at(
                                    &self.env,
                                    environment,
                                    &id,
                                    turn,
                                    Tries::Once,
                                );
                                tokio::select! {
                                    done = stop => match done {
                                        Ok(_) => true,
                                        Err(refused) if refused.is_final => {
                                            tracing::warn!(
                                                run = run_id,
                                                step,
                                                error = refused.reason,
                                                "Workflow agent stop refused"
                                            );
                                            true
                                        }
                                        Err(_) => false,
                                    },
                                    () = self.env.clock.sleep(STOP_TIMEOUT) => false,
                                }
                            }
                            None => true,
                        };
                        done.then_some((step, thread, turn))
                    })
                    .buffer_unordered(STOP_CONCURRENCY)
                    .filter_map(|stopped| async move { stopped })
                    .collect()
                    .await
            }
            None => Vec::new(),
        };
        let idle = idle_before && !locked(&self.turns).starting.contains_key(run_id);
        self.write(run_id, move |run| {
            run.steps_cancelled(END_STEP, &stopped, idle)
        })
        .await
    }

    /// The cancels that were cut short before every agent was stopped.
    pub(crate) async fn recover_cancels(&self) -> Result<(), RunError> {
        let cut_short = self
            .store
            .read(move |conn| store::cancels_cut_short(conn, END_STEP))
            .await?;
        let failed: Vec<RunError> = futures_util::stream::iter(cut_short)
            .map(|run_id| async move {
                if locked(&self.cancelling).contains(&run_id) {
                    return None;
                }
                let stopped = self.stop_turns(&run_id).await;
                stopped.err().map(RunError::from)
            })
            .buffer_unordered(STOP_CONCURRENCY)
            .filter_map(|error| async move { error })
            .collect()
            .await;
        match failed.into_iter().next() {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{duration_text, id_of};

    /// `Duration.format`, as Effect prints it.
    #[test]
    fn a_time_limit_reads_as_upstream_writes_it() {
        assert_eq!(duration_text(0), "0");
        assert_eq!(duration_text(90_000), "1m 30s");
        assert_eq!(duration_text(3_600_000), "1h");
        assert_eq!(duration_text(90_061_001), "1d 1h 1m 1s 1ms");
    }

    #[test]
    fn a_turns_id_is_made_of_the_steps_key() {
        assert_eq!(
            id_of("run/step/0"),
            "workflow:feeaa2ed9445d34c50e4fea4e7228c76ae796db3a4fd98a1a5dc6cf166921fef"
        );
    }
}
