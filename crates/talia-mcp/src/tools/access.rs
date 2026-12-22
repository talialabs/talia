//! Who may do what to which thread (`threadAccess.ts`, `McpToolAccess.ts`).

#![allow(
    dead_code,
    reason = "the tools that change threads are not registered yet"
)]

use std::path::PathBuf;
use std::sync::Arc;

use serde_json::{Map, Value};
use talia_app::{Need, ServerOptions, Want};
use talia_kernel::{
    DispatchError, DispatchOptions, Dispatched, Dispatcher, Env, Reads, SettingsReader,
};
use talia_model::{ClientCommand, Command, ProviderInteractionMode, RuntimeMode, Thread, ThreadId};
use talia_prims::js;
use talia_provider::McpCapability;
use talia_shell::{ProjectShells, ShellReader};
use talia_store::Store;
use tokio::sync::{OnceCell, Semaphore, SemaphorePermit};

use super::threads::links;
use crate::caller::Caller;
use crate::tool::ToolError;

/// How many long reads may run at once (`historyReads`), so that agents leave
/// database readers to the user.
pub(crate) const HISTORY_READS: usize = 2;
const LINKED_THREADS_HINT: &str = " Thread ids belong to one environment: for a thread on a linked one, find it with `t3_environment_links` and pass its `environmentId` to a tool that takes one.";

/// What the tools use of the server.
pub(crate) struct Services {
    pub store: Need<Store>,
    pub env: Need<Env>,
    pub options: Need<ServerOptions>,
    pub reads: Want<dyn Reads>,
    pub dispatcher: Want<dyn Dispatcher>,
    pub settings: Want<dyn SettingsReader>,
    pub projects: Want<dyn ProjectShells>,
    pub environment_id: OnceCell<String>,
    pub history: Semaphore,
}

/// The calling thread as it is now.
pub(crate) struct Calling {
    pub caller: Arc<Caller>,
    pub shell: Value,
    pub runtime_mode: RuntimeMode,
    pub interaction_mode: ProviderInteractionMode,
}

pub(crate) fn text<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key).and_then(Value::as_str)
}

/// `unavailable`: the agent is not told what broke, the log is.
pub(crate) fn unavailable(error: impl std::fmt::Display) -> ToolError {
    tracing::warn!(%error, "an MCP tool failed");
    ToolError::orchestrator(
        "orchestration_error",
        "The operation could not be completed.",
    )
}

pub(crate) fn failed(error: impl std::fmt::Display) -> ToolError {
    ToolError::orchestrator("orchestration_error", error.to_string())
}

fn name<T: serde::Serialize>(mode: &T) -> String {
    match serde_json::to_value(mode) {
        Ok(Value::String(name)) => name,
        _ => String::new(),
    }
}

/// `isRuntimeModeAbove`.
fn rank(mode: &str) -> u8 {
    match mode {
        "approval-required" => 0,
        "auto-accept-edits" => 1,
        "auto" => 2,
        _ => 3,
    }
}

/// The caller's own modes allow what the target may do
/// (`assertTargetWithinLimits`).
fn within_limits(calling: &Calling, target: &Value) -> Result<(), ToolError> {
    let target_runtime = text(target, "runtimeMode").unwrap_or_default();
    let target_interaction = text(target, "interactionMode").unwrap_or_default();
    let (runtime, interaction) = (name(&calling.runtime_mode), name(&calling.interaction_mode));
    let code = if rank(target_runtime) > rank(&runtime) {
        "runtime_mode_escalation_denied"
    } else if interaction == "plan" && target_interaction != "plan" {
        "interaction_mode_escalation_denied"
    } else {
        return Ok(());
    };
    let id = text(target, "id").unwrap_or_default();
    Err(ToolError::orchestrator(
        code,
        format!(
            "Thread \"{id}\" runs in {target_runtime}/{target_interaction}, above this caller's {runtime}/{interaction} limit. For linked calls, this limit is also capped by the link's approved access. This call does not create an approval request. Have the user act directly in the target thread through an authorized client."
        ),
    ))
}

/// `isLiveCallerShell`: its turn runs, or a subagent of it still works in the
/// background.
fn is_live(shell: &Value, instance: &str) -> bool {
    let background = shell
        .get("pendingBackgroundTasks")
        .and_then(Value::as_array)
        .is_some_and(|tasks| {
            tasks.iter().any(|task| {
                text(task, "kind") == Some("subagent")
                    && text(task, "providerInstanceId") == Some(instance)
            })
        });
    text(shell, "archivedAt").is_none()
        && text(shell, "providerInstanceId") == Some(instance)
        && (text(shell, "activeRunId").is_some() || background)
}

/// What the agent reads when its command was refused (`dispatchFailure`).
pub(crate) fn dispatch_failure(error: &DispatchError) -> ToolError {
    let cut = |text: &str| -> String { text.chars().take(1000).collect() };
    match error {
        DispatchError::AboveModeLimit {
            thread_id,
            mode,
            runtime_mode,
            interaction_mode,
            ..
        } => ToolError::orchestrator(
            &format!("{mode}_mode_escalation_denied"),
            format!(
                "Thread {thread_id} now runs in {}/{} mode, above this caller's. Its user changed it while this call ran.",
                name(runtime_mode),
                name(interaction_mode)
            ),
        ),
        DispatchError::AboveCeiling { .. } | DispatchError::SelectionBusy { .. } => {
            ToolError::orchestrator("invalid_request", error.to_string())
        }
        DispatchError::SteerBlockedByQuestion { .. }
        | DispatchError::SubagentReadOnly { .. }
        | DispatchError::ThreadMoved { .. } => {
            ToolError::orchestrator("thread_not_sendable", error.to_string())
        }
        DispatchError::PreviouslyRejected { detail, .. } => {
            ToolError::orchestrator("orchestration_error", cut(detail))
        }
        // Upstream's cause is the reason as text, or an error of its own that
        // the agent does not see. A reason has nothing underneath.
        DispatchError::Dispatch {
            cause: Some(cause), ..
        }
        | DispatchError::Rejected {
            cause: Some(cause), ..
        } if is_reason(cause.as_ref()) => {
            ToolError::orchestrator("orchestration_error", cut(&cause.to_string()))
        }
        _ => unavailable(error),
    }
}

/// Whether the cause was made from text. Rust gives such errors a type of its
/// own without a name to compare, whose debug form is the quoted text.
fn is_reason(cause: &(dyn std::error::Error + 'static)) -> bool {
    let shown = cause.to_string();
    !shown.is_empty() && cause.source().is_none() && format!("{cause:?}") == format!("{shown:?}")
}

impl Services {
    pub fn shells(&self) -> ShellReader {
        ShellReader::new(
            self.store.get().as_ref().clone(),
            None,
            self.env.get().clock.clone(),
        )
    }

    pub async fn environment_id(&self) -> Result<&str, ToolError> {
        let read = self.environment_id.get_or_try_init(|| async {
            let folder: PathBuf = self.options.get().state_dir.clone();
            let uuids = Arc::clone(&self.env.get().uuids);
            let read = move || talia_auth::environment_id(&folder, uuids.as_ref());
            tokio::task::spawn_blocking(read)
                .await
                .map_err(unavailable)?
                .map_err(unavailable)
        });
        Ok(read.await?.as_str())
    }

    /// Waits for one of the places for long reads.
    pub async fn history_read(&self) -> Result<SemaphorePermit<'_>, ToolError> {
        self.history.acquire().await.map_err(unavailable)
    }

    /// The thread as the sidebar shows it. `None` once it is deleted.
    pub async fn shell(&self, thread_id: &str) -> Result<Option<Value>, talia_shell::ReadError> {
        let shell = self.shells().thread_shell(thread_id).await?;
        Ok(shell.map(talia_shell::Shell::into_value))
    }

    /// `readCaller`: the credential may control threads, and its thread exists.
    pub async fn caller(&self, caller: &Arc<Caller>) -> Result<Calling, ToolError> {
        if !caller.may(McpCapability::Orchestration) {
            return Err(ToolError::orchestrator(
                "capability_denied",
                "This credential cannot control threads.",
            ));
        }
        self.load_caller(caller).await
    }

    pub fn reads(&self) -> Result<&Arc<dyn Reads>, ToolError> {
        self.reads
            .get()
            .ok_or_else(|| unavailable("no thread reads"))
    }

    fn dispatcher(&self) -> Result<&Arc<dyn Dispatcher>, ToolError> {
        self.dispatcher
            .get()
            .ok_or_else(|| unavailable("no dispatcher"))
    }

    /// `requireProject`.
    pub async fn require_project(&self, id: &str) -> Result<(), ToolError> {
        let listed = match self.projects.get() {
            Some(projects) => projects.list().await.map_err(failed)?,
            None => Vec::new(),
        };
        if listed.iter().any(|project| project.id.as_str() == id) {
            return Ok(());
        }
        Err(ToolError::orchestrator(
            "invalid_request",
            format!("Project {id} was not found."),
        ))
    }

    /// `loadCaller`.
    pub async fn load_caller(&self, caller: &Arc<Caller>) -> Result<Calling, ToolError> {
        let id = caller.grant.thread_id.as_str();
        let shell = self.shell(id).await.map_err(unavailable)?;
        let Some(shell) = shell else {
            return Err(ToolError::orchestrator(
                "thread_not_found",
                "The calling thread was not found.",
            ));
        };
        let mode = |key: &str| shell.get(key).cloned().unwrap_or_default();
        Ok(Calling {
            caller: Arc::clone(caller),
            runtime_mode: serde_json::from_value(mode("runtimeMode")).map_err(unavailable)?,
            interaction_mode: serde_json::from_value(mode("interactionMode"))
                .map_err(unavailable)?,
            shell,
        })
    }

    /// `actsAsCaller`: only an agent that works may act.
    pub async fn acting_caller(&self, caller: &Arc<Caller>) -> Result<Calling, ToolError> {
        let calling = self.load_caller(caller).await?;
        if is_live(&calling.shell, caller.grant.instance_id.as_str()) {
            return Ok(calling);
        }
        Err(ToolError::orchestrator(
            "parent_not_active",
            "The calling provider no longer owns an active thread run.",
        ))
    }

    /// `writesThreads`: the agent works, and the thread it changes may not do
    /// more than itself. A thread that does not exist is for the tool to
    /// report.
    pub async fn writing_caller(
        &self,
        caller: &Arc<Caller>,
        target: Option<&str>,
    ) -> Result<Calling, ToolError> {
        let calling = self.acting_caller(caller).await?;
        let own = caller.grant.thread_id.as_str();
        if let Some(target) = target.filter(|target| *target != own)
            && let Some(shell) = self.shell(target).await.map_err(unavailable)?
        {
            within_limits(&calling, &shell)?;
        }
        Ok(calling)
    }

    /// Runs a command for the caller. The engine checks the modes again under
    /// the thread's lock.
    pub async fn dispatch(
        &self,
        calling: &Calling,
        command: Value,
    ) -> Result<Dispatched, DispatchFailure> {
        let command: ClientCommand =
            serde_json::from_value(command).map_err(DispatchFailure::Malformed)?;
        let options = DispatchOptions {
            mode_limit: Some((calling.runtime_mode, calling.interaction_mode)),
            ..DispatchOptions::default()
        };
        let dispatcher = self.dispatcher().map_err(DispatchFailure::Unavailable)?;
        let dispatched = dispatcher.dispatch(Command::from(command), options);
        dispatched.await.map_err(DispatchFailure::Refused)
    }

    /// `threadNotFound`: says which thread the caller may have meant.
    pub async fn not_found(&self, thread_id: &str, message: &str) -> ToolError {
        let environment = match self.environment_id().await {
            Ok(id) => id,
            Err(error) => return error,
        };
        let failure = |message: String| ToolError::orchestrator("thread_not_found", message);
        if thread_id == environment {
            return failure(format!(
                "`{thread_id}` is this environment's id, not a thread id. In `t3-thread://v2/<environmentId>/<threadId>`, pass the final segment as `threadId`."
            ));
        }
        let mut suggested = None;
        for candidate in links::candidates(thread_id, environment) {
            if matches!(self.shell(&candidate).await, Ok(Some(_))) {
                suggested = Some(candidate);
                break;
            }
        }
        if let Some(meant) = &suggested
            && links::has_thread_links(thread_id)
        {
            return failure(format!(
                "`{thread_id}` is a thread link, not a thread id. Pass `{meant}` instead."
            ));
        }
        let hint = suggested.map_or_else(String::new, |meant| format!(" Did you mean `{meant}`?"));
        failure(format!("{message}{hint}{LINKED_THREADS_HINT}"))
    }

    /// `readThread` without records: the calling thread when none is named.
    pub async fn thread(
        &self,
        caller: &Arc<Caller>,
        thread_id: Option<&str>,
    ) -> Result<(Calling, Thread), ToolError> {
        let calling = self.caller(caller).await?;
        let id = thread_id.unwrap_or(caller.grant.thread_id.as_str());
        let found = match ThreadId::try_from(id.to_owned()) {
            Ok(id) => self.reads()?.find_thread(&id).await,
            Err(_) => Ok(None),
        };
        match found.map_err(unavailable)? {
            Some(thread) if thread.deleted_at.is_none() => Ok((calling, thread)),
            _ => Err(self.not_found(id, "The thread was not found.").await),
        }
    }

    /// Every environment but this one needs a link, and links are not built.
    pub async fn only_here(&self, arguments: &Map<String, Value>) -> Result<(), ToolError> {
        let Some(named) = id_argument(arguments, "environmentId") else {
            return Ok(());
        };
        if named == self.environment_id().await? {
            return Ok(());
        }
        Err(ToolError::orchestrator(
            "orchestration_error",
            format!(
                "This environment is not linked to {named}. t3_environment_links lists the linked ones."
            ),
        ))
    }

    /// A part that makes a command's and a message's id new.
    pub fn new_id(&self) -> String {
        self.env.get().uuids.v4().to_string()
    }

    /// `newCommandId`.
    pub fn new_command_id(&self) -> String {
        format!("mcp:{}", self.env.get().uuids.v4())
    }
}

pub(crate) enum DispatchFailure {
    Malformed(serde_json::Error),
    Refused(DispatchError),
    Unavailable(ToolError),
}

impl From<DispatchFailure> for ToolError {
    fn from(failure: DispatchFailure) -> Self {
        match failure {
            DispatchFailure::Unavailable(error) => error,
            DispatchFailure::Malformed(error) => unavailable(error),
            DispatchFailure::Refused(error) => dispatch_failure(&error),
        }
    }
}

/// An id as upstream decodes it: without the space around it.
pub(crate) fn id_argument<'a>(arguments: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    arguments.get(key).and_then(Value::as_str).map(js::trim)
}
