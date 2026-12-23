//! What Codex reports, as adapter events: the notification handlers of
//! `CodexAdapter.ts`, without the process, the files and the clock.
//!
//! [`Events`] is one session, behind one lock. Every call returns a [`Step`]:
//! events to send on, in order, and then things to do that need Codex or the
//! server.

mod again;
mod agent;
mod apps;
mod compaction;
mod embeds;
mod failure;
mod finish;
mod goals;
mod items;
mod messages;
mod records;
mod requests;
mod startup;
mod steers;
mod subagents;
mod suggest;
mod text;
mod tools;
mod turn;
mod usage;

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use indexmap::IndexMap;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use talia_contracts::OrchestrationV2Notification;
use talia_contracts::OrchestrationV2TurnItemStatus as TurnItemStatus;
use talia_model::*;
use talia_prims::UuidSource;
use talia_prims::datetime::Zone;
use talia_provider::{AdapterEvent, StartTurn};

use self::again::Continuation;
use self::agent::{Selection, Subagent};
use self::finish::Waiting;
use self::goals::Goals;
use self::messages::ReasoningPart;
use self::text::Coalescer;
use self::turn::{Phase, Turn};
use self::usage::Usage;
use crate::host::StoppedCommands;
use crate::limits;

pub(crate) use self::again::Permit;
pub(crate) use self::finish::StopTarget;
pub(crate) use self::goals::{GoalTurn, describe as describe_goal, read as read_goal};
pub(crate) use self::requests::Approval;
use self::startup::Startup;
use self::subagents::Early;
pub(crate) use self::suggest::Suggestion;
pub(crate) use self::turn::PendingSteer;

/// How often a text that is being written is sent on.
const TEXT_INTERVAL: i64 = 50;
/// A plan is stored three times, so less often.
const PLAN_INTERVAL: i64 = 400;

/// What a step asks the session to do.
#[derive(Debug)]
pub(crate) enum Action {
    /// A command ended after its turn: ask for a new turn that says so.
    Wake {
        thread: ThreadId,
        provider_thread: ProviderThreadId,
        detail: String,
        notification: Option<Box<OrchestrationV2Notification>>,
    },
    /// Ask Codex which commands of a finished turn still run.
    SettleCommands { native_thread: String, turn: String },
    /// Ask for the account's limits, then call [`Events::limits_read`].
    ReadLimits { revision: u64 },
    /// The account's limits changed.
    Limits(Vec<Value>),
    /// Codex goes on trying after its time was up.
    Interrupt { native_thread: String, turn: String },
    /// Start a turn that takes the place of a failed one, then call
    /// [`Events::again_refused`] if it did not start.
    TryAgain {
        native_thread: String,
        input: Arc<StartTurn>,
        permit: Permit,
    },
    /// Pause the goal of a run that is over, then call
    /// [`Events::goal_paused`].
    PauseGoal {
        native_thread: String,
        waits_for_wake: bool,
    },
    /// Stop a turn of a goal that belongs to no run.
    StopGoalTurn {
        native_thread: String,
        turn: String,
        how: GoalTurn,
    },
    /// Ask what the person may write next.
    Suggest(Box<Suggestion>),
    /// Read the app of an MCP call, then call [`Events::app_captured`].
    CaptureApp {
        turn: String,
        item: String,
        thread: ThreadId,
        native_thread: Option<String>,
        server: String,
        tool: String,
        uri: String,
    },
    /// Ask what a subagent runs on, then call [`Events::model_read`].
    ReadModel { native_thread: String },
    /// An MCP server of a thread started, or did not.
    McpServer {
        thread: ThreadId,
        name: String,
        /// Whether a sign-in would help, for one that failed.
        failed: Option<bool>,
        provider_thread: ProviderThreadId,
    },
}

/// Events in order, then actions.
#[derive(Debug, Default)]
pub(crate) struct Step {
    pub events: Vec<AdapterEvent>,
    pub actions: Vec<Action>,
}

impl Step {
    fn extend(&mut self, more: Self) {
        self.events.extend(more.events);
        self.actions.extend(more.actions);
    }

    fn push<T: DeserializeOwned>(
        &mut self,
        value: Value,
        event: impl FnOnce(Box<T>) -> AdapterEvent,
    ) {
        match record(value) {
            Ok(value) => self.events.push(event(Box::new(value))),
            // Codex sent something the schema has no place for.
            Err(error) => tracing::warn!(%error, "dropped an event of Codex"),
        }
    }

    fn node(&mut self, node: Value) {
        self.push(node, AdapterEvent::NodeUpdated);
    }

    fn message(&mut self, message: Value) {
        self.push(message, AdapterEvent::MessageUpdated);
    }

    fn plan(&mut self, plan: Value) {
        self.push(plan, AdapterEvent::PlanUpdated);
    }

    fn turn(&mut self, thread: &ThreadId, turn: Value) {
        let thread = Some(thread.clone());
        self.push(turn, |turn| AdapterEvent::TurnUpdated {
            thread,
            turn,
            retained_requests: None,
        });
    }

    fn item(&mut self, item: Value) {
        self.scoped_item(item, false);
    }

    fn scoped_item(&mut self, item: Value, session_scoped: bool) {
        self.push(item, |item| AdapterEvent::TurnItemUpdated {
            item,
            rate_limited: None,
            retry_model: None,
            session_scoped,
        });
    }

    fn row(&mut self, item: TurnItem, rate_limited: Option<bool>) {
        self.events.push(AdapterEvent::TurnItemUpdated {
            item: Box::new(item),
            rate_limited,
            retry_model: None,
            session_scoped: false,
        });
    }
}

/// A record of the contract from its JSON. A key left out here is left out
/// when the record is written, as upstream does.
pub(crate) fn record<T: DeserializeOwned>(value: Value) -> Result<T, serde_json::Error> {
    talia_contracts::stored::as_written(|| serde_json::from_value(value))
}

/// The turns of other runs when a turn was asked for.
pub(crate) type Earlier = HashSet<String>;

/// A turn that was sent, or is about to be, and that Codex has not named.
struct Pending {
    input: Arc<StartTurn>,
    has_prompt: bool,
    sent: bool,
}

/// A turn that no run owns, until Codex says that it ended.
struct Orphan {
    turn: String,
    /// It is interrupted as soon as it starts.
    interrupt_on_start: bool,
}

pub(crate) struct Events {
    uuids: Arc<dyn UuidSource>,
    /// The zone Codex writes times in.
    zone: Zone,
    turns: IndexMap<String, Turn>,
    pending: HashMap<String, Pending>,
    /// Turns that ended other than well.
    terminalized: HashSet<String>,
    messages: Coalescer,
    reasoning: Coalescer,
    plans: Coalescer,
    parts: IndexMap<String, ReasoningPart>,
    plan_ids: HashMap<String, PlanId>,
    usage: HashMap<String, Usage>,
    /// What Codex says each thread runs on, unless it rerouted it since.
    selections: HashMap<String, Selection>,
    rerouted_turns: HashMap<String, String>,
    rerouted_threads: HashSet<String>,
    limits: Option<Value>,
    limits_revision: u64,
    /// The failure row of each thread that hit its limit.
    limited: IndexMap<ProviderThreadId, TurnItem>,
    /// Terminals that wait for the account's limits.
    waiting: Vec<Waiting>,
    /// Ends of stopped runs, by their turns, that wait for their subagents.
    deferred: Vec<(Vec<String>, AdapterEvent)>,
    /// Second tries that Codex has not named yet, by native thread.
    continuing: HashMap<String, Continuation>,
    /// The turns of each run that had more than one, oldest first
    /// (`continuedRuns`).
    runs: Vec<Vec<(String, ProviderTurnId)>>,
    /// Commands the user stopped, which ask for no turn.
    pub stopped_commands: Arc<StoppedCommands>,
    orphans: HashMap<String, Orphan>,
    /// The native turns that a later run found open and stopped.
    orphaned: Vec<String>,
    /// By native thread.
    subagents: IndexMap<String, Subagent>,
    /// Turns of threads nobody knows yet.
    early: HashMap<String, Vec<Early>>,
    /// Turns that ended while their subagents went on: what those ask is shown
    /// in them.
    ended: HashMap<String, Turn>,
    goals: Goals,
    pub startup: Startup,
}

impl Events {
    pub fn new(uuids: Arc<dyn UuidSource>, zone: Zone, session: ProviderSession) -> Self {
        Self {
            uuids,
            zone,
            turns: IndexMap::new(),
            pending: HashMap::new(),
            terminalized: HashSet::new(),
            messages: Coalescer::new(TEXT_INTERVAL),
            reasoning: Coalescer::new(TEXT_INTERVAL),
            plans: Coalescer::new(PLAN_INTERVAL),
            parts: IndexMap::new(),
            plan_ids: HashMap::new(),
            usage: HashMap::new(),
            selections: HashMap::new(),
            rerouted_turns: HashMap::new(),
            rerouted_threads: HashSet::new(),
            limits: None,
            limits_revision: 0,
            limited: IndexMap::new(),
            waiting: Vec::new(),
            deferred: Vec::new(),
            continuing: HashMap::new(),
            runs: Vec::new(),
            stopped_commands: Arc::default(),
            orphans: HashMap::new(),
            orphaned: Vec::new(),
            subagents: IndexMap::new(),
            early: HashMap::new(),
            ended: HashMap::new(),
            goals: Goals::default(),
            startup: Startup::new(session),
        }
    }

    fn active(&mut self, turn: &str) -> Option<&mut Turn> {
        self.turns
            .get_mut(turn)
            .filter(|turn| turn.phase == Phase::Active)
    }

    /// `resolveItemEventContext`: a finished turn whose work goes on counts.
    fn live(&mut self, turn: &str) -> Option<&mut Turn> {
        self.turns
            .get_mut(turn)
            .filter(|turn| turn.phase != Phase::Over)
    }

    /// One notification of the app-server. `before` is the answer to
    /// [`Self::unknown_agent`]: how many turns that agent had.
    pub fn notification(
        &mut self,
        method: &str,
        params: &Value,
        before: i64,
        now: Timestamp,
    ) -> Step {
        let mut step = Step::default();
        let turn = params["turnId"].as_str().unwrap_or_default();
        let thread = params["threadId"].as_str().unwrap_or_default();
        match method {
            "item/agentMessage/delta" => self.message_delta(turn, params, now, &mut step),
            "item/commandExecution/outputDelta" => {
                if let Some(turn) = self.live(turn) {
                    step.events.push(AdapterEvent::CommandOutput {
                        thread: turn.thread.clone(),
                        item: records::item_id(params["itemId"].as_str().unwrap_or_default()),
                        chunk: params["delta"].as_str().unwrap_or_default().to_owned(),
                        replace: false,
                    });
                }
            }
            "item/reasoning/summaryTextDelta" => {
                self.reasoning_delta(turn, params, "summary", now, &mut step);
            }
            "item/reasoning/textDelta" => {
                self.reasoning_delta(turn, params, "content", now, &mut step);
            }
            "item/plan/delta" => self.plan_delta(turn, params, now, &mut step),
            "turn/plan/updated" => self.todo_list(turn, params, now, &mut step),
            "account/rateLimits/updated" => self.rate_limits(&params["rateLimits"], now, &mut step),
            "thread/tokenUsage/updated" => self.token_usage(thread, turn, params, now, &mut step),
            "thread/settings/updated" => {
                self.rerouted_threads.remove(thread);
                let settings = &params["threadSettings"];
                let options = (settings.get("effort"), settings.get("serviceTier"));
                self.selects(thread, &settings["model"], options, now, &mut step);
            }
            "model/rerouted" => {
                if let Some(model) = params["toModel"].as_str() {
                    self.rerouted_turns
                        .insert(turn.to_owned(), model.to_owned());
                }
                self.rerouted_threads.insert(thread.to_owned());
                self.selects(thread, &params["toModel"], (None, None), now, &mut step);
            }
            "mcpServer/startupStatus/updated" if self.is_subagent(thread) => {}
            "mcpServer/startupStatus/updated" => self.mcp_startup(thread, params, now, &mut step),
            "hook/completed" => self.hook_completed(thread, turn, params, now, &mut step),
            "turn/started" => self.turn_started(thread, &params["turn"], now, &mut step),
            "turn/completed" => self.turn_completed(thread, &params["turn"], now, &mut step),
            "error" => self.error(turn, params, now, &mut step),
            "thread/closed" => self.thread_closed(thread, now, &mut step),
            "thread/goal/updated" => {
                self.goal_changed(thread, goals::read(&params["goal"]), now, &mut step);
            }
            "thread/goal/cleared" => self.goal_changed(thread, None, now, &mut step),
            "item/autoApprovalReview/completed" => self.auto_review(turn, params),
            "item/started" => self.item_started(turn, params, before, now, &mut step),
            "item/completed" => self.item_completed(turn, params, before, now, &mut step),
            _ => {}
        }
        step
    }

    /// A resume applies new settings without a word of them.
    pub fn resumed_with(&mut self, thread: &str, answer: &Value, now: Timestamp) -> Step {
        let mut step = Step::default();
        self.rerouted_threads.remove(thread);
        let options = (answer.get("reasoningEffort"), answer.get("serviceTier"));
        self.selects(thread, &answer["model"], options, now, &mut step);
        step
    }

    /// Codex forgot turns of a thread, and counts from there.
    pub fn reverted(&mut self, thread: &str) {
        self.usage.remove(thread);
    }

    /// The model a finished turn ran on, if Codex said so.
    fn executed_model(&mut self, thread: &str, turn: &str) -> Option<String> {
        if let Some(model) = self.rerouted_turns.remove(turn) {
            return Some(model);
        }
        (!self.rerouted_threads.contains(thread))
            .then(|| self.selections.get(thread).map(|it| it.model.clone()))
            .flatten()
    }

    /// A turn is about to be sent. Codex may start one of its own before.
    /// Gives the turns other runs have by now: Codex can name one of them again
    /// after it is over.
    pub fn prepare_turn(&mut self, native_thread: &str, input: &Arc<StartTurn>) -> Earlier {
        let pending = Pending {
            input: Arc::clone(input),
            has_prompt: false,
            sent: false,
        };
        self.pending.insert(native_thread.to_owned(), pending);
        let turns = self.turns.values().filter(|turn| turn.phase != Phase::Over);
        let turns = turns.filter(|turn| turn.input.attempt_id != input.attempt_id);
        // Those talia stopped itself are forgotten once they ended.
        let stopped = self.orphaned.iter().cloned();
        turns
            .map(|turn| turn.native.clone())
            .chain(stopped)
            .collect()
    }

    /// `turn/start` goes out now, so the next turn that starts is the run's.
    pub fn turn_sent(&mut self, native_thread: &str, has_prompt: bool) {
        if let Some(pending) = self.pending.get_mut(native_thread) {
            pending.sent = true;
            pending.has_prompt = has_prompt;
        }
    }

    /// The turn could not be started.
    pub fn turn_refused(&mut self, native_thread: &str, input: &Arc<StartTurn>) {
        if self
            .pending
            .get(native_thread)
            .is_some_and(|pending| Arc::ptr_eq(&pending.input, input))
        {
            self.pending.remove(native_thread);
        }
    }

    /// Whether the turn Codex answers with is another run's.
    pub fn is_of_earlier_run(&mut self, turn: &str, earlier: &Earlier, input: &StartTurn) -> bool {
        earlier.contains(turn) || { self.active(turn) }
            .is_some_and(|turn| turn.input.attempt_id != input.attempt_id)
    }

    /// The answer to `turn/start`: `turn/started` may have come before it, and
    /// a turn without a start time waits in Codex's queue.
    pub fn turn_accepted(&mut self, native_thread: &str, turn: &Value, now: Timestamp) -> Step {
        let mut step = Step::default();
        if self.pending.contains_key(native_thread) {
            let queued = turn["startedAt"].is_null();
            self.open_turn(native_thread, turn, queued, now, &mut step);
        }
        step
    }

    fn turn_started(&mut self, thread: &str, turn: &Value, now: Timestamp, step: &mut Step) {
        let id = turn["id"].as_str().unwrap_or_default();
        if let Some(known) = self.active(id) {
            known.queued = false;
            return;
        }
        if let Some(orphan) = self.orphans.get_mut(thread)
            && orphan.turn == id
            && std::mem::take(&mut orphan.interrupt_on_start)
        {
            step.actions.push(Action::Interrupt {
                native_thread: thread.to_owned(),
                turn: id.to_owned(),
            });
            return;
        }
        if self.pending.get(thread).is_some_and(|pending| pending.sent) {
            self.open_turn(thread, turn, false, now, step);
            return;
        }
        if self.goal_turn(thread, turn, now, step) {
            return;
        }
        let started_at = time_of(&turn["startedAt"], now);
        self.child_started(thread, id, started_at, now, step);
    }

    /// `registerRootTurn`.
    fn open_turn(
        &mut self,
        thread: &str,
        native: &Value,
        queued: bool,
        now: Timestamp,
        step: &mut Step,
    ) {
        let Some(pending) = self.pending.remove(thread) else {
            return;
        };
        let id = native["id"].as_str().unwrap_or_default();
        let started = time_of(&native["startedAt"], now);
        let mut turn = Turn::new(pending.input, id, thread, started);
        turn.queued = queued;
        turn.prompt = pending.has_prompt.then_some(true);
        if !self.continues(thread, &mut turn) {
            // A subagent of an earlier turn can still ask on its behalf.
            let mut ended = std::mem::take(&mut self.ended);
            ended.retain(|id, it| it.native_thread != thread || self.owns_subagents(id));
            self.ended = ended;
        }
        self.begin(turn, now, step);
    }

    /// What every turn of a run begins with.
    fn begin(&mut self, turn: Turn, now: Timestamp, step: &mut Step) {
        let thread = turn.native_thread.as_str();
        self.startup.turn_opened(thread, now, step);
        self.limited.shift_remove(&turn.provider_thread.id);
        let usage = self.usage.entry(thread.to_owned()).or_default();
        usage.begin(&turn.native);
        step.turn(&turn.thread, records::provider_turn(&turn, "running", None));
        self.startup.knows(thread, &turn.provider_thread);
        step.extend(self.show_goal(thread, false, now));
        self.startup.report(thread, step);
        self.turns.insert(turn.native.clone(), turn);
    }

    fn token_usage(
        &mut self,
        thread: &str,
        turn: &str,
        params: &Value,
        now: Timestamp,
        step: &mut Step,
    ) {
        let usage = &params["tokenUsage"];
        self.usage
            .entry(thread.to_owned())
            .or_default()
            .report(turn, usage);
        let Some(turn) = self.active(turn) else {
            return;
        };
        let last = |key: &str| usage["last"][key].as_i64().unwrap_or(0).max(0);
        let mut record = records::provider_turn(turn, "running", None);
        record["tokenUsage"] = json!({
            "usedTokens": last("totalTokens"),
            "maxTokens": usage["modelContextWindow"],
            "inputTokens": last("inputTokens"),
            "cachedInputTokens": last("cachedInputTokens"),
            "outputTokens": last("outputTokens"),
            "reasoningOutputTokens": last("reasoningOutputTokens"),
            "updatedAt": now,
        });
        turn.context_used = u64::try_from(last("totalTokens")).ok();
        step.turn(&turn.thread, record);
    }

    fn rate_limits(&mut self, reported: &Value, now: Timestamp, step: &mut Step) {
        let before = std::mem::take(&mut self.limits);
        self.limits = limits::merge(before.as_ref(), reported);
        self.limits_revision += 1;
        for item in self.limited.values_mut() {
            let TurnItem::Error(row) = item else {
                continue;
            };
            if row.failure.reset_at.as_ref().is_some_and(Option::is_some) {
                continue;
            }
            let Some(at) = failure::reset_at(&row.failure, self.limits.as_ref(), None) else {
                continue;
            };
            row.failure.reset_at = Some(Some(at));
            row.updated_at = now;
            step.row(item.clone(), None);
        }
        let changed = limits::changed(reported, before.as_ref());
        if !changed.is_empty() {
            step.actions.push(Action::Limits(changed));
        }
    }

    fn error(&mut self, turn: &str, params: &Value, now: Timestamp, step: &mut Step) {
        let error = &params["error"];
        let Some(turn) = self.active(turn) else {
            return;
        };
        if params["willRetry"] != true {
            turn.failure = Some(failure::latest(error));
            return;
        }
        let previous = turn.retry.take();
        turn.retry = failure::retry(error, previous, turn, now);
        if let Some(retry) = &turn.retry {
            let limited = failure::http_status(&retry.info) == Some(429);
            step.row(
                failure::retry_row(turn, retry, TurnItemStatus::Running, now),
                limited.then_some(true),
            );
        }
    }

    /// When [`Events::tick`] has something to do.
    pub fn next_wakeup(&self) -> Option<i64> {
        let texts = [&self.messages, &self.reasoning, &self.plans];
        let retries = self
            .turns
            .values()
            .filter(|turn| turn.phase == Phase::Active && !turn.interrupting)
            .filter_map(|turn| match &turn.again {
                Some(_) if self.goals.is_stopping(&turn.native_thread) => None,
                Some(again) => Some(again.due),
                None => turn.retry.as_ref().map(finish::deadline),
            });
        texts
            .into_iter()
            .filter_map(Coalescer::due)
            .chain(retries)
            .chain(self.goals.wakeups())
            .min()
    }

    pub fn tick(&mut self, now: Timestamp) -> Step {
        let mut step = Step::default();
        for update in self.messages.flush(now) {
            self.show_message(&update, now, &mut step);
        }
        for update in self.reasoning.flush(now) {
            self.show_reasoning(&update, now, &mut step);
        }
        for update in self.plans.flush(now) {
            self.show_plan(&update, now, &mut step);
        }
        self.end_stalled(now, &mut step);
        self.start_again(now, &mut step);
        self.end_goals(now, &mut step);
        step
    }

    /// `emitSystemNotice`: a warning of this server in a turn.
    pub fn warn(&mut self, turn: &str, key: &str, title: &str, text: &str, now: Timestamp) -> Step {
        let mut step = Step::default();
        if let Some(turn) = self.live(turn) {
            step.item(records::notice(
                turn,
                key,
                title,
                text,
                Some("warning"),
                now,
            ));
        }
        step
    }

    fn hook_completed(
        &mut self,
        thread: &str,
        turn: &str,
        params: &Value,
        now: Timestamp,
        step: &mut Step,
    ) {
        let run = &params["run"];
        let Some(turn) = self
            .active(turn)
            .filter(|turn| turn.native_thread == thread)
        else {
            return;
        };
        let text = |kind: &str| {
            let entries = run["entries"].as_array().into_iter().flatten();
            let texts: Vec<String> = entries
                .filter(|entry| entry["kind"] == kind)
                .filter_map(|entry| entry["text"].as_str())
                .map(|text| talia_prims::js::trim(&plain_text(text)).to_owned())
                .filter(|text| !text.is_empty())
                .collect();
            texts.join("\n")
        };
        let source = match run["source"].as_str() {
            Some(source) => format!(" ({source})"),
            None => String::new(),
        };
        let name = format!(
            "{} hook{source}",
            run["eventName"].as_str().unwrap_or_default()
        );
        let warning = text("warning");
        if !warning.is_empty() {
            let count = turn.positions.len();
            let id = run["id"].as_str().unwrap_or_default();
            let key = format!("hook-warning:{}:{id}:{count}", turn.id);
            step.item(records::notice(turn, &key, &name, &warning, None, now));
        }
        let reason = text("stop");
        if run["status"] == "stopped" && !reason.is_empty() {
            turn.hook_stop = Some(format!("{name}: {reason}"));
        }
    }

    fn auto_review(&mut self, turn: &str, params: &Value) {
        let review = &params["review"];
        let (Some(target), Some(why)) = (
            params["targetItemId"].as_str().filter(|id| !id.is_empty()),
            failure::text_of(&review["rationale"]),
        ) else {
            return;
        };
        if review["status"] == "denied"
            && let Some(turn) = self.live(turn)
        {
            let text = format!("Auto-review denied this command: {why}");
            turn.denials.insert(target.to_owned(), text);
        }
    }
}

/// `codexTimestamp`: seconds, or now when Codex named no time.
pub(crate) fn time_of(seconds: &Value, now: Timestamp) -> Timestamp {
    // Whole milliseconds, as JavaScript's `Date` has them.
    #[allow(clippy::cast_possible_truncation)]
    let millis = seconds.as_f64().map(|seconds| (seconds * 1000.0) as i64);
    millis.and_then(Timestamp::from_epoch_millis).unwrap_or(now)
}

fn time_of_millis(millis: &Value, now: Timestamp) -> Timestamp {
    millis
        .as_i64()
        .and_then(Timestamp::from_epoch_millis)
        .unwrap_or(now)
}

/// `terminalOutputPlainText`.
fn plain_text(text: &str) -> std::borrow::Cow<'_, str> {
    regex!(ESCAPES, r"\x1b(?:\[[0-?]*[ -/]*[@-~]|[ -/]+[0-~]|[78=>])");
    ESCAPES.replace_all(text, "")
}
