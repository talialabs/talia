//! How Kiro differs from other agents
//! (`packages/provider-kiro/src/server/{adapter,acpSupport,constants}.ts`).

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_acp::error::{AcpError, INTERNAL_ERROR};
use talia_acp::flavor::{Card, Flavor, Rewrite, Start, SubagentReport, SubagentStatus};
use talia_acp::js::Object;
use talia_acp::model::{CallStatus, ToolCall, tool_call};
use talia_acp::native::{Compaction, PromptStart, Steering, TurnFork};
use talia_acp::permission;
use talia_acp::policy::{Disposition, Policy};
use talia_acp::runtime::{Runtime, choices};
use talia_claude::settings::set;
use talia_claude_cli::{Command, Env};
use talia_contracts::OrchestrationV2ProviderFailureClass as FailureClass;
use talia_model::*;
use talia_prims::Clock;
use talia_prims::js::trim;
use talia_provider::failure::{FailureInput, provider_failure};
use talia_provider::{OpenSession, RuntimePolicy};

use crate::models::{AGENT_OPTION, DEFAULT};
use crate::notes::{NoteFilter, shows_prompt_running};
use crate::settings::Instance;
use crate::status::Defaults;

/// Kiro's default engine is a server this does not speak, so V3 is asked for.
/// `--auth-method=cli` keeps access tokens inside Kiro.
const ARGS: [&str; 3] = ["acp", "--agent-engine=v3", "--auth-method=cli"];
const AUTOPILOT_OPTION: &str = "autopilot";
const MODEL_OPTION: &str = "model";
const EFFORT_OPTION: &str = "effortLevel";
/// The id a thread's effort has in the app.
const EFFORT_SELECTION: &str = "reasoningEffort";
/// How long Kiro has to offer the model just written; 2.27.0 takes 40-90 ms.
const MODEL_OFFERED: Duration = Duration::from_secs(2);
const LOOK_AGAIN: Duration = Duration::from_millis(20);
/// The call of its own with which Kiro fetches an account's cloud settings.
const CLOUD_CONFIG: &str = "fetch_cloud_config";
const COMPACT_METHOD: &str = "_kiro/session/compact";
const STEER_METHOD: &str = "_session/steer";
/// Past the 0-0.5 s in which cancels were seen dropped.
const CANCEL_HOLD: Duration = Duration::from_secs(2);

#[must_use]
pub fn command(instance: &Instance, env: Env, cwd: &str) -> Command {
    Command {
        program: instance.binary.clone(),
        args: ARGS.iter().map(|&arg| arg.to_owned()).collect(),
        env,
        cwd: Some(PathBuf::from(cwd)),
    }
}

/// What a session offers the agent. Kiro loads the user's hooks only when the
/// client opts in; `v2` makes Kiro run them itself.
#[must_use]
pub fn client_capabilities() -> Value {
    json!({
        "fs": {"readTextFile": false, "writeTextFile": false},
        "terminal": false,
        "elicitation": {"form": {}},
        "_meta": {"kiro": {"hooks": {"enabled": true, "v2": true}}},
    })
}

fn capabilities() -> &'static ProviderCapabilities {
    static CAPABILITIES: OnceLock<ProviderCapabilities> = OnceLock::new();
    CAPABILITIES.get_or_init(|| {
        serde_json::from_str(include_str!("../data/capabilities.json"))
            .expect("the embedded capabilities are generated and tested")
    })
}

/// The string a thread picked for an option beside its model.
fn picked(selection: &ModelSelection, id: &str) -> Option<String> {
    let options = selection.options.iter().flat_map(|options| options.iter());
    let mut options = options.filter_map(|option| serde_json::to_value(option).ok());
    let found = options.find(|option| option["id"] == id)?;
    found["value"].as_str().map(str::to_owned)
}

fn values(option: &Value) -> impl Iterator<Item = &str> {
    choices(option)
        .into_iter()
        .filter_map(|choice| choice["value"].as_str())
}

/// The option that picks the model, once Kiro offers it.
fn model_option(options: &[Value]) -> Option<&Value> {
    options
        .iter()
        .find(|option| option["id"] == MODEL_OPTION || option["category"] == "model")
}

/// The value of the select option that picks the model.
fn current_model(options: &[Value]) -> Option<String> {
    let option = model_option(options).filter(|option| option["type"] == "select")?;
    option["currentValue"].as_str().map(str::to_owned)
}

/// Selects the thread's agent, before the model, because a switch brings the
/// agent's own. One the session does not list is left out: Kiro would take it
/// and not switch.
async fn apply_agent(runtime: &Runtime, selection: &ModelSelection) -> Result<bool, AcpError> {
    let Some(wanted) = picked(selection, AGENT_OPTION) else {
        return Ok(false);
    };
    let options = runtime.config_options();
    let Some(option) = options
        .iter()
        .find(|option| option["id"] == AGENT_OPTION && option["type"] == "select")
        .filter(|option| option["currentValue"] != wanted.as_str())
    else {
        return Ok(false);
    };
    if !values(option).any(|value| value == wanted) {
        tracing::warn!("Kiro does not list the thread's agent");
        return Ok(false);
    }
    runtime
        .set_config_option(AGENT_OPTION, &json!(wanted))
        .await?;
    Ok(true)
}

/// Writes the thread's model, also before Kiro offers the option and when it
/// does not list the model: Kiro fails the next prompt on one it cannot use.
/// Says which model the session then runs, as far as is known.
async fn apply_model(
    runtime: &Runtime,
    selection: &ModelSelection,
    default: &str,
    switched: bool,
) -> Result<Option<String>, AcpError> {
    let options = runtime.config_options();
    let option = model_option(&options);
    let current = current_model(&options);
    let wanted = trim(&selection.model);
    let is_default = wanted.is_empty() || wanted == DEFAULT;
    // Before Kiro offers the option the session is new and runs the default
    // already, unless a switch of agent has just moved it.
    let offered = option.is_some_and(|option| option["type"] == "select");
    if is_default && !offered && !switched {
        return Ok(current);
    }
    let wanted = if is_default { default } else { wanted };
    if current.as_deref() == Some(wanted) {
        return Ok(current);
    }
    let id = option.and_then(|option| option["id"].as_str());
    let id = id.unwrap_or(MODEL_OPTION);
    runtime.set_unlisted_option(id, &json!(wanted)).await?;
    Ok(Some(wanted.to_owned()))
}

/// Writes the thread's effort once Kiro offers the model just written: before
/// that it ignores the option, and a change of model resets it.
async fn apply_effort(
    runtime: &Runtime,
    selection: &ModelSelection,
    model: Option<&str>,
    clock: &dyn Clock,
) -> Result<(), AcpError> {
    let Some(wanted) = picked(selection, EFFORT_SELECTION) else {
        return Ok(());
    };
    let shown = async {
        while let Some(model) = model
            && current_model(&runtime.config_options()).as_deref() != Some(model)
        {
            clock.sleep(LOOK_AGAIN).await;
        }
    };
    let shown = talia_prims::clock::timeout(clock, MODEL_OFFERED, shown).await;
    if shown.is_none() {
        tracing::warn!("Kiro did not offer the model's reasoning effort");
        return Ok(());
    }
    let options = runtime.config_options();
    let effort = options
        .iter()
        .find(|option| option["id"] == EFFORT_OPTION && option["type"] == "select");
    if !effort.is_some_and(|option| values(option).any(|value| value == wanted)) {
        return Ok(());
    }
    match runtime
        .set_config_option(EFFORT_OPTION, &json!(wanted))
        .await
    {
        // The level is one Kiro has just offered, so it can be logged.
        Err(AcpError::Request { code, .. }) => {
            tracing::warn!(wanted, code, "Kiro rejected the reasoning effort");
            Ok(())
        }
        set => set,
    }
}

fn record(value: Option<&Value>) -> Option<&Object> {
    value.and_then(Value::as_object)
}

fn filled(value: Option<&Value>) -> Option<&str> {
    value?.as_str().filter(|text| !trim(text).is_empty())
}

/// The files of an end-of-turn "Review changes" card, each once.
fn reviewed_files(kiro: &Object) -> Vec<&str> {
    let mut seen = HashSet::new();
    let entries = kiro.get("files").and_then(Value::as_array);
    entries
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            filled(
                Some(entry)
                    .filter(|it| it.is_string())
                    .or(entry.get("path")),
            )
        })
        .filter(|path| seen.insert(path.strip_prefix("file://").unwrap_or(path)))
        .collect()
}

/// What Kiro says beside a request (`kiroApprovalPresentation`): the files of
/// a review, or the resource of a consent that names no tracked path.
#[must_use]
pub fn card(request: &Object) -> Card {
    let Some(kiro) = record(request.get("_meta")).and_then(|meta| record(meta.get("kiro"))) else {
        return Card::default();
    };
    if kiro.get("type").and_then(Value::as_str) == Some("turn_approval") {
        let files = reviewed_files(kiro);
        return Card {
            kind: Some("file-change"),
            prompt: (!files.is_empty()).then(|| files.join("\n")),
        };
    }
    let consent = record(kiro.get("consent"));
    let Some(resource) = filled(consent.and_then(|consent| consent.get("resource"))) else {
        return Card::default();
    };
    let capability = consent
        .and_then(|consent| consent.get("capability"))
        .and_then(Value::as_str)
        .or_else(|| kiro.get("toolId").and_then(Value::as_str));
    let parsed = permission::parse(request).kind;
    let kind = match capability {
        _ if parsed != "unknown" => None,
        Some("fs_write") => Some("file-change"),
        Some("fs_read") => Some("file-read"),
        _ => None,
    };
    let empty = Object::new();
    let call = record(request.get("toolCall")).unwrap_or(&empty);
    let subject = record(request.get("subject"));
    let has_command = subject.is_some_and(|subject| {
        subject.get("type").and_then(Value::as_str) == Some("command")
            && filled(subject.get("command")).is_some()
    });
    let has_detail = has_command
        || tool_call(call, Some(CallStatus::Pending)).is_some_and(|call| call.command.is_some())
        || (matches!(parsed.as_str(), "read" | "edit" | "delete" | "move")
            && !permission::file_paths(call).is_empty());
    let prompt = (!has_detail).then(|| {
        if kind == Some("file-read") || parsed == "read" {
            format!("Read {resource}")
        } else {
            resource.to_owned()
        }
    });
    Card { kind, prompt }
}

fn offers_kind(request: &Object, kind: &str) -> bool {
    let options = request.get("options").and_then(Value::as_array);
    options.into_iter().flatten().any(|option| {
        option["kind"] == kind && !trim(option["optionId"].as_str().unwrap_or("")).is_empty()
    })
}

/// The answers a Kiro request can honour (`kiroApprovalOptions`). Its
/// `allow_always` saves a consent rule for the workspace or wider, so it is
/// offered only where there is no answer for once.
#[must_use]
pub fn card_options(request: &Object) -> Vec<Value> {
    let mut options = Vec::new();
    let mut offer = |decision: &str, label: &str| {
        options.push(json!({"decision": decision, "label": label}));
    };
    if offers_kind(request, "allow_once") {
        offer("accept", "Allow once");
    } else if offers_kind(request, "allow_always") {
        offer("acceptForSession", "Always allow");
    }
    if offers_kind(request, "reject_once") {
        offer("decline", "Deny");
    }
    offer("cancel", "Cancel");
    options
}

/// A policy may approve only for once: where Kiro offers no such answer the
/// user is asked, rather than a grant saved that outlives the thread.
#[must_use]
pub fn disposition(policy: &Policy, request: &Object) -> Disposition {
    match policy.permission(request) {
        Disposition::Allow if !offers_kind(request, "allow_once") => Disposition::Ask,
        other => other,
    }
}

/// The subtask a frame belongs to, and what kind of frame it is.
fn subtask(meta: Option<&Value>) -> Option<(&str, Option<&str>)> {
    let kiro = record(record(meta)?.get("kiro"))?;
    let kind = match kiro.get("kind") {
        None => None,
        Some(kind) => Some(kind.as_str()?),
    };
    Some((kiro.get("agentSubtaskId")?.as_str()?, kind))
}

/// The `invoke_sub_agent` call; it completes with the subagent's last answer.
#[must_use]
pub fn subagent(call: &ToolCall) -> Option<SubagentReport> {
    let (session, kind) = subtask(call.data.get("meta"))?;
    if kind != Some("agent-subtask") {
        return None;
    }
    let input = record(call.data.get("rawInput"));
    let said = |key: &str| input.and_then(|input| input.get(key)?.as_str());
    let input = said("name").zip(said("prompt"));
    let prompt = match input {
        Some((_, prompt)) => prompt,
        None => call.title.as_deref().unwrap_or("Kiro sub-agent"),
    };
    Some(SubagentReport {
        task: call.id.clone(),
        prompt: prompt.to_owned(),
        title: input.map(|(name, _)| name.to_owned()),
        model: None,
        status: match call.status {
            Some(CallStatus::Failed) => SubagentStatus::Failed,
            Some(CallStatus::Completed) => SubagentStatus::Completed,
            _ => SubagentStatus::Running,
        },
        session: Some(session.to_owned()),
        result: call
            .data
            .get("rawOutput")
            .and_then(Value::as_str)
            .map(str::to_owned),
    })
}

/// What Kiro reports, made into what the sessions read.
#[derive(Default)]
pub struct Updates {
    /// The cloud-settings calls that run, by session and call.
    hidden: HashSet<(String, String)>,
    notes: NoteFilter,
}

impl Updates {
    /// Whether the update belongs to the cloud-settings call, which is not the
    /// user's turn. Only the call names it; its updates name the call.
    fn hides(&mut self, session: &str, update: &Object) -> bool {
        let is_call = matches!(
            update.get("sessionUpdate").and_then(Value::as_str),
            Some("tool_call" | "tool_call_update" | "tool_call_content_chunk")
        );
        if !is_call {
            return false;
        }
        let call = update.get("toolCallId").and_then(Value::as_str);
        let key = (session.to_owned(), call.unwrap_or("").to_owned());
        let meta = record(update.get("_meta")).and_then(|meta| record(meta.get("kiro")));
        if meta.and_then(|kiro| kiro.get("toolId")?.as_str()) == Some(CLOUD_CONFIG) {
            self.hidden.insert(key.clone());
        } else if !self.hidden.contains(&key) {
            return false;
        }
        let status = update.get("status").and_then(Value::as_str);
        if matches!(status, Some("completed" | "failed")) {
            self.hidden.remove(&key);
        }
        true
    }
}

impl Rewrite for Updates {
    /// Kiro runs subagents inside the thread's session and marks their frames,
    /// which are given the subtask's id as their session.
    fn update(&mut self, params: &mut Object) -> bool {
        let session = params.get("sessionId").and_then(Value::as_str);
        let session = session.unwrap_or("").to_owned();
        let Some(update) = record(params.get("update")) else {
            return true;
        };
        if self.hides(&session, update) {
            return false;
        }
        let child = match subtask(update.get("_meta")) {
            Some((id, kind)) if kind != Some("agent-subtask") => Some(id.to_owned()),
            _ => None,
        };
        let session = match child {
            Some(child) => {
                params.insert("sessionId".to_owned(), json!(child));
                child
            }
            None => session,
        };
        self.notes.strip(&session, params);
        true
    }
}

/// Kiro answers a `/compact` prompt as chat, so its own request compacts, on
/// deployments whose greeting lists it (`kiroCompactSession`).
impl Compaction for Kiro {
    fn supported(&self, initialized: &Value) -> bool {
        let methods = &initialized["agentCapabilities"]["_meta"]["kiro"]["extensionMethods"];
        let methods = methods.as_array();
        methods.is_some_and(|methods| {
            methods.iter().all(Value::is_string) && methods.iter().any(|it| it == COMPACT_METHOD)
        })
    }

    fn request(&self, session: &str) -> (&'static str, Value) {
        (COMPACT_METHOD, json!({"sessionId": session}))
    }

    fn compacted(&self, answer: &Value) -> Result<(), AcpError> {
        match answer["success"] == true {
            true => Ok(()),
            false => Err(AcpError::request(
                INTERNAL_ERROR,
                "Kiro could not compact the conversation.",
            )),
        }
    }
}

/// Kiro gives each prompt an id, and `session/fork` with it keeps the session
/// up to and including the reply to that prompt (`kiroForkFromTurn`).
impl TurnFork for Kiro {
    fn supported(&self, initialized: &Value) -> bool {
        let fork = &initialized["agentCapabilities"]["sessionCapabilities"]["fork"];
        fork["_meta"]["kiro"]["messageId"] == true
    }

    fn native_turn(&self, update: &Value) -> Option<String> {
        if update["sessionUpdate"] != "session_info_update" {
            return None;
        }
        let kiro = &update["_meta"]["kiro"];
        let assigned = kiro["kind"] == "user_message_id_assigned";
        kiro["userMessageId"]
            .as_str()
            .filter(|_| assigned)
            .map(str::to_owned)
    }

    fn meta(&self, native: &str) -> Value {
        json!({"kiro": {"messageId": native}})
    }
}

/// Kiro queues a steer, then reports `steering_injected` with its id once the
/// model reads it (`kiroSteering`).
impl Steering for Kiro {
    fn request(&self, session: &str, text: &str) -> (&'static str, Value) {
        let params = json!({"sessionId": session, "message": text});
        (STEER_METHOD, params)
    }

    fn queued(&self, answer: &Value) -> Result<Option<String>, AcpError> {
        match answer["messageId"].as_str() {
            Some(id) if answer["queued"] == true => Ok(Some(id.to_owned())),
            _ => Err(AcpError::request(
                INTERNAL_ERROR,
                "Kiro did not queue the steering message.",
            )),
        }
    }

    fn injected(&self, update: &Value) -> Option<String> {
        if update["sessionUpdate"] != "session_info_update" {
            return None;
        }
        let kiro = &update["_meta"]["kiro"];
        let injected = kiro["kind"] == "steering_injected";
        kiro["messageId"]
            .as_str()
            .filter(|_| injected)
            .map(str::to_owned)
    }
}

/// Kiro 2.27.1 can drop a cancel sent just after `session/prompt` and run the
/// turn to completion.
impl PromptStart for Kiro {
    fn shows(&self, update: &Value) -> bool {
        shows_prompt_running(update)
    }

    fn bound(&self) -> Duration {
        CANCEL_HOLD
    }
}

pub struct Kiro {
    /// The instance's id.
    pub id: String,
    pub instance: Arc<Instance>,
    /// Shared with the instance's entry in the provider list.
    pub defaults: Arc<Defaults>,
    pub clock: Arc<dyn Clock>,
}

#[async_trait]
impl Flavor for Kiro {
    fn driver(&self) -> &'static str {
        crate::DRIVER
    }

    fn harness(&self) -> &'static str {
        "Kiro"
    }

    fn capabilities(&self) -> ProviderCapabilities {
        capabilities().clone()
    }

    async fn start(&self, session: &OpenSession, cwd: &str) -> Result<Start, AcpError> {
        let mut env = self.instance.env.clone();
        for (name, value) in &session.runtime_policy.environment {
            set(&mut env, name, value.reveal());
        }
        Ok(Start {
            keep: None,
            command: command(&self.instance, env, cwd),
            auth_method: None,
            authenticate_eagerly: false,
            client_info: json!({"name": "t3-code", "version": "0.0.0"}),
            client_capabilities: client_capabilities(),
        })
    }

    fn compaction(&self) -> Option<&dyn Compaction> {
        Some(self)
    }

    fn turn_fork(&self) -> Option<&dyn TurnFork> {
        Some(self)
    }

    fn steering(&self) -> Option<&dyn Steering> {
        Some(self)
    }

    fn prompt_start(&self) -> Option<&dyn PromptStart> {
        Some(self)
    }

    fn tool_exposure(&self) -> Option<&'static str> {
        Some("deferred-proxy")
    }

    fn model_option_arrives_late(&self) -> bool {
        true
    }

    async fn select_model(
        &self,
        runtime: &Runtime,
        selection: &ModelSelection,
    ) -> Result<(), AcpError> {
        let switched = apply_agent(runtime, selection).await?;
        let default = self.defaults.get(&self.id);
        let model = apply_model(runtime, selection, &default, switched).await?;
        apply_effort(runtime, selection, model.as_deref(), &*self.clock).await
    }

    /// Setting the agent again after the model would bring its own model back.
    fn owns_option(&self, id: &str) -> bool {
        id == EFFORT_SELECTION || id == AGENT_OPTION
    }

    /// Autopilot only for an unrestricted full-access thread: any override
    /// keeps Kiro supervised, so that its review at the end of a turn and every
    /// tool prompt reach the policy.
    fn session_config(&self, policy: &RuntimePolicy) -> Vec<(&'static str, &'static str)> {
        let unrestricted = policy.runtime_mode == RuntimeMode::FullAccess
            && policy.approval_policy.is_none()
            && policy.sandbox_policy.is_none();
        vec![(AUTOPILOT_OPTION, if unrestricted { "on" } else { "off" })]
    }

    fn permission(&self, policy: &Policy, request: &Object) -> Disposition {
        disposition(policy, request)
    }

    fn card(&self, request: &Object, _detail: Option<&str>, _tracked: Option<&ToolCall>) -> Card {
        card(request)
    }

    fn card_options(&self, request: &Object) -> Option<Vec<Value>> {
        Some(card_options(request))
    }

    fn rewrite(&self) -> Option<Box<dyn Rewrite>> {
        Some(Box::new(Updates::default()))
    }

    fn subagent(&self, call: &ToolCall) -> Option<SubagentReport> {
        subagent(call)
    }

    /// Upstream's Kiro adapter does not leave them idle at the end of a turn
    /// (no `subagentsIdleOnTurnCompletion`).
    fn subagents_outlive_turns(&self) -> bool {
        true
    }

    /// `kiroPromptFailure`: errors of a prompt are written for the user, such as
    /// the one about a model that is not available. Those of other requests are
    /// not shown.
    fn prompt_failure(&self, error: &AcpError) -> Option<ProviderFailure> {
        let AcpError::Request { code, message, .. } = error else {
            return None;
        };
        Some(provider_failure(FailureInput {
            message: Some(message),
            code: Some(&code.to_string()),
            class: Some(FailureClass::ProviderError),
            ..FailureInput::default()
        }))
    }

    /// Kiro answers such errors with the code that elsewhere asks for a sign-in.
    fn requires_sign_in(&self, _error: &AcpError) -> bool {
        false
    }
}
