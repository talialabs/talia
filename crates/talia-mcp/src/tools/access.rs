//! Who may do what to which thread (`threadAccess.ts`, `McpToolAccess.ts`).

use std::path::PathBuf;
use std::sync::Arc;

use crate::preview_themes::PreviewThemes;
use serde_json::{Map, Value};
use talia_app::{Need, ServerOptions, Want};
use talia_contracts::AuthMcpClientAccess as Access;
use talia_kernel::{
    AgentCaller, DispatchError, DispatchOptions, Dispatched, Dispatcher, Env, EventSink,
    LinkedEnvironments, PageRenderer, Reads, SettingsReader, WorktreeRestore,
};
use talia_model::{ClientCommand, Command, ProviderInteractionMode, RuntimeMode, Thread, ThreadId};
use talia_prims::js;
use talia_provider::{McpCapability, McpSessions};
use talia_shell::{ProjectShells, ShellReader};
use talia_store::Store;
use tokio::sync::{OnceCell, Semaphore, SemaphorePermit};

use super::threads::links;
use crate::caller::{Caller, Who};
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
    pub sink: Want<dyn EventSink>,
    pub restore: Want<dyn WorktreeRestore>,
    pub settings: Want<dyn SettingsReader>,
    pub projects: Want<dyn ProjectShells>,
    /// The other machines of the user.
    pub linked: Want<dyn LinkedEnvironments>,
    /// The headless browser that draws an agent's page.
    pub renderer: Want<dyn PageRenderer>,
    /// The colours of the clients that look at a thread.
    pub themes: Want<PreviewThemes>,
    /// Keeps what a shown page was, for the adapter of an agent that loses it.
    pub sessions: Want<McpSessions>,
    pub environment_id: OnceCell<String>,
    pub history: Semaphore,
}

/// The caller as it is now.
pub(crate) struct Calling {
    pub caller: Arc<Caller>,
    /// The calling thread. A linked environment has none here.
    pub shell: Option<Value>,
    pub runtime_mode: RuntimeMode,
    pub interaction_mode: ProviderInteractionMode,
}

/// `linkOriginIsFenced`
pub(crate) fn fences(origin: &Value) -> bool {
    origin.is_object() && text(origin, "access") != Some("full-access") && origin["adopted"] != true
}

/// What a refusal says of work that a link started (`outsideLinkMessage`).
pub(crate) fn from_link(origin: &Value, message: &str) -> String {
    let label = text(origin, "label").unwrap_or_default();
    format!(
        "This work was started from {label} through a linked environment, so {message} A link paired with full access is not limited this way."
    )
}

impl Calling {
    /// A field of the calling thread.
    pub fn own(&self, key: &str) -> Option<&str> {
        text(self.shell.as_ref()?, key)
    }

    /// The link the caller acts for: its own, or the one that started its
    /// thread (`callerLinkOrigin`).
    pub fn link_origin(&self) -> Option<Value> {
        let shell = self.shell.as_ref();
        let started = shell.and_then(|shell| shell.get("linkOrigin"));
        let started = started.filter(|origin| origin.is_object()).cloned();
        started.or_else(|| self.caller.link().map(|link| link.origin()))
    }

    /// The link that holds the caller to its own work: one below full access
    /// (`fencingLinkOrigin`).
    pub fn fence(&self) -> Option<Value> {
        self.link_origin().filter(fences)
    }

    /// `assertNotLinked`: such work never changes what the environment already
    /// has.
    pub fn not_linked(&self, what: &str) -> Result<(), ToolError> {
        match self.fence() {
            None => Ok(()),
            Some(origin) => Err(ToolError::orchestrator(
                "capability_denied",
                from_link(&origin, &format!("it cannot {what}.")),
            )),
        }
    }

    /// `assertSameLink`: of the threads here it changes only those the same
    /// link started.
    pub fn same_link(&self, target: &Value) -> Result<(), ToolError> {
        match self.fence() {
            Some(origin) if target["linkOrigin"]["sessionId"] != origin["sessionId"] => {
                Err(ToolError::orchestrator(
                    "capability_denied",
                    from_link(&origin, "it may change only threads that link started."),
                ))
            }
            _ => Ok(()),
        }
    }

    /// `assertBroadestAccess`: work that picks its own modes is for a caller
    /// with the most there is. No organisation here narrows what that is.
    pub fn broadest_access(&self, what: &str) -> Result<(), ToolError> {
        let (runtime, interaction) = (self.runtime_mode, self.interaction_mode);
        if runtime == RuntimeMode::FullAccess && interaction == ProviderInteractionMode::Default {
            return Ok(());
        }
        Err(ToolError::orchestrator(
            "capability_denied",
            format!(
                "Only a caller with full-access/default access can {what}, because that work picks its own modes. This caller is limited to {}/{}.",
                name(&runtime),
                name(&interaction),
            ),
        ))
    }

    /// `assertFullAccessNamingLink`.
    pub fn full_access(&self, message: &str, what: &str) -> Result<(), ToolError> {
        if self.runtime_mode == RuntimeMode::FullAccess
            && self.interaction_mode == ProviderInteractionMode::Default
        {
            return Ok(());
        }
        let message = match self.fence() {
            None => message.to_owned(),
            Some(origin) => {
                let access = text(&origin, "access").map(|access| format!("{access} "));
                let access = access.unwrap_or_default();
                from_link(
                    &origin,
                    &format!(
                        "it has that link's {access}access, which is below the full access needed to {what}."
                    ),
                )
            }
        };
        Err(ToolError::orchestrator("capability_denied", message))
    }

    /// `resolveProjectId`.
    pub fn project<'a>(&'a self, named: Option<&'a str>) -> Result<&'a str, ToolError> {
        let found = named.or_else(|| self.own("projectId"));
        found.ok_or_else(|| {
            ToolError::orchestrator(
                "target_required",
                "Pass projectId: this MCP client is not running inside a T3 thread.",
            )
        })
    }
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
    if { calling.caller.link() }.is_some_and(|link| link.refuses(target_runtime)) {
        return Err(ToolError::orchestrator(
            code,
            format!(
                "Thread \"{id}\" runs in {target_runtime}/{target_interaction}, above the environment link's approved {runtime} access, not the caller's own mode. Link the environments again with broader access to allow this. This call does not create an approval request. Have the user act directly in the target thread through an authorized client."
            ),
        ));
    }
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
        let id = match &caller.who {
            Who::Agent(grant) => grant.thread_id.as_str(),
            Who::Outside(client) => {
                let (runtime_mode, interaction_mode) = client.modes();
                return Ok(Calling {
                    caller: Arc::clone(caller),
                    shell: None,
                    runtime_mode,
                    interaction_mode,
                });
            }
        };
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
            shell: Some(shell),
        })
    }

    /// `writingCaller`: only an agent that works may act, and only a client that
    /// may change something here.
    pub async fn acting_caller(&self, caller: &Arc<Caller>) -> Result<Calling, ToolError> {
        if caller
            .outside()
            .is_some_and(|it| it.access == Access::ReadOnly)
        {
            return Err(ToolError::orchestrator(
                "capability_denied",
                "This tool changes the environment, and this MCP client was approved for read-only access.",
            ));
        }
        let calling = self.load_caller(caller).await?;
        let (Some(shell), Who::Agent(grant)) = (&calling.shell, &caller.who) else {
            return Ok(calling);
        };
        if is_live(shell, grant.instance_id.as_str()) {
            return Ok(calling);
        }
        Err(ToolError::orchestrator(
            "parent_not_active",
            "The calling provider no longer owns an active thread run.",
        ))
    }

    /// `writesThreads`: the agent works, and the thread it changes may not do
    /// more than itself and is of the same link, if the caller's work is a
    /// link's. A thread that does not exist is for the tool to report.
    pub async fn writing_caller(
        &self,
        caller: &Arc<Caller>,
        target: Option<&str>,
    ) -> Result<Calling, ToolError> {
        let calling = self.acting_caller(caller).await?;
        let own = caller.thread_id().map(ThreadId::as_str);
        if let Some(target) = target.filter(|target| Some(*target) != own)
            && let Some(shell) = self.shell(target).await.map_err(unavailable)?
        {
            within_limits(&calling, &shell)?;
            calling.same_link(&shell)?;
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
    pub async fn not_found(&self, caller: &Caller, thread_id: &str, message: &str) -> ToolError {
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
        if let Some(linked) = self.linked.get()
            && linked
                .find(thread_id)
                .await
                .is_ok_and(|link| link.is_some())
        {
            return failure(format!(
                "`{thread_id}` is a linked environment's id, not a thread id. Pass it as `environmentId`, and pass the final segment of `t3-thread://v2/<environmentId>/<threadId>` as `threadId`."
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
        // Work of a link would be pointed at links it may not use.
        let own = match caller.thread_id() {
            Some(id) => self.shell(id.as_str()).await.ok().flatten(),
            None => None,
        };
        let fenced = own.is_some_and(|shell| fences(&shell["linkOrigin"]));
        let links_hint = match caller.link().is_some() || fenced {
            true => "",
            false => LINKED_THREADS_HINT,
        };
        failure(format!("{message}{hint}{links_hint}"))
    }

    /// `readThread` without records: the calling thread when none is named.
    pub async fn thread(
        &self,
        caller: &Arc<Caller>,
        thread_id: Option<&str>,
    ) -> Result<(Calling, Thread), ToolError> {
        let calling = self.caller(caller).await?;
        let id = own_or(caller, thread_id)?;
        let found = match ThreadId::try_from(id.to_owned()) {
            Ok(id) => self.reads()?.find_thread(&id).await,
            Err(_) => Ok(None),
        };
        match found.map_err(unavailable)? {
            Some(thread) if thread.deleted_at.is_none() => Ok((calling, thread)),
            _ => Err(self
                .not_found(caller, id, "The thread was not found.")
                .await),
        }
    }

    /// The agent as the services behind the tools know it.
    pub async fn agent_caller(
        &self,
        caller: &Caller,
        operation: &str,
    ) -> Result<AgentCaller, ToolError> {
        let grant = caller.agent_for(operation)?;
        Ok(AgentCaller {
            thread_id: grant.thread_id.clone(),
            instance_id: grant.instance_id.clone(),
            request_namespace: grant.credential_id.clone(),
            may_orchestrate: caller.may(McpCapability::Orchestration),
            environment_id: self.environment_id().await?.to_owned(),
        })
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

/// The thread named, or the caller's own (`resolveThreadId`).
pub(crate) fn own_or<'a>(caller: &'a Caller, named: Option<&'a str>) -> Result<&'a str, ToolError> {
    let id = named.or_else(|| caller.thread_id().map(ThreadId::as_str));
    id.ok_or_else(|| {
        ToolError::orchestrator(
            "target_required",
            "Pass threadId: this MCP client is not running inside a T3 thread.",
        )
    })
}

/// An id as upstream decodes it: without the space around it.
pub(crate) fn id_argument<'a>(arguments: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    arguments.get(key).and_then(Value::as_str).map(js::trim)
}
