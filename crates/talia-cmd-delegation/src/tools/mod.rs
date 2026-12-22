//! The tools agents delegate with: `delegate_task`, `task_status` and
//! `task_cancel` (`mcp/OrchestratorMcpService.ts`). They answer and refuse in
//! upstream's words and know nothing of the protocol that carries the call.

use serde_json::{Map, Value};
use talia_kernel::{DispatchError, DispatchOptions, Dispatched, RecordFilter};
use talia_model::*;
use talia_prims::ids;
use talia_rules as rules;

use crate::Delegation;

mod arguments;
mod cancel;
mod delegate;
mod modes;
mod provider;
mod status;
mod target;

/// The tools [`Delegation::call_tool`] has.
pub const TOOLS: [&str; 3] = ["delegate_task", "task_status", "task_cancel"];

/// The agent that calls a tool (`McpInvocationScope`).
#[derive(Clone, Debug)]
pub struct ToolCaller {
    pub thread_id: ThreadId,
    pub instance_id: ProviderInstanceId,
    /// Two sessions may use the same request id for different calls. This tells
    /// them apart (`requestNamespace`).
    pub namespace: String,
    /// Its credential allows orchestration.
    pub may_orchestrate: bool,
    /// The environment this server is.
    pub environment_id: String,
}

impl ToolCaller {
    /// The command a call dispatches, the same when the call is repeated with
    /// its request id (`stableCommandId`).
    fn command_id(&self, operation: &str, request_key: &str) -> Result<CommandId, Failure> {
        let id = ids::join("command:mcp", &[&self.namespace, operation, request_key]);
        CommandId::new(id).map_err(Failure::internal)
    }
}

/// What an agent is told instead of a result (`OrchestratorMcpFailure`).
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
#[error("{message}")]
pub struct Failure {
    pub code: &'static str,
    pub message: String,
}

impl Failure {
    fn new(code: &'static str, message: impl Into<String>) -> Self {
        let message = message.into();
        Self { code, message }
    }

    fn internal(error: impl std::fmt::Display) -> Self {
        Self::new("orchestration_error", error.to_string())
    }

    /// The operation is missing something this server should have.
    fn unavailable() -> Self {
        Self::internal("The operation could not be completed.")
    }
}

/// What to tell of an error: the most specific sentence of it and its causes
/// (`userFacingDispatchErrorMessage`), or its own.
fn told(error: &DispatchError) -> String {
    let mut messages = vec![error.to_string()];
    let mut cause = std::error::Error::source(error);
    while let Some(error) = cause {
        messages.push(error.to_string());
        cause = error.source();
    }
    let sentence = rules::dispatch_error_message(messages.iter().map(String::as_str));
    sentence.unwrap_or(&messages[0]).to_owned()
}

/// The run an agent is working in (`latestActiveRun`).
fn latest_active_run<'a>(runs: impl IntoIterator<Item = &'a Run>) -> Option<&'a Run> {
    let active = runs.into_iter().filter(|run| rules::is_active_run(run));
    active.max_by_key(|run| run.ordinal)
}

/// The shell of a thread whose agent may still call tools
/// (`isLiveCallerShell`): it has a run, or a background subagent of its agent
/// that outlived one.
fn is_live(shell: &ThreadShell, instance: &ProviderInstanceId) -> bool {
    shell.archived_at.is_none()
        && shell.provider_instance_id == *instance
        && (shell.active_run_id.is_some()
            || rules::has_pending_background_subagent(
                &shell.pending_background_tasks,
                Some(instance.as_str()),
            ))
}

impl Delegation {
    /// Runs one of [`TOOLS`]. `arguments` fit the tool's input schema.
    pub async fn call_tool(
        &self,
        caller: &ToolCaller,
        name: &str,
        arguments: Map<String, Value>,
    ) -> Result<Value, Failure> {
        let shell = self.shell(&caller.thread_id).await?;
        let Some(shell) = shell else {
            let why = "The calling thread was not found.";
            return Err(Failure::new("thread_not_found", why));
        };
        if !is_live(&shell, &caller.instance_id) {
            let why = "The calling provider no longer owns an active thread run.";
            return Err(Failure::new("parent_not_active", why));
        }
        if !caller.may_orchestrate {
            let why = "This MCP credential does not grant orchestration capabilities.";
            return Err(Failure::new("capability_denied", why));
        }
        match name {
            "delegate_task" => self.delegate_task(caller, arguments).await,
            "task_status" => {
                let task_id = arguments::task_id(&arguments)?;
                let read = self.read_task(caller, &task_id, false, true).await?;
                Ok(read.answer)
            }
            "task_cancel" => {
                // Half a cancel would leave work running that nobody asks about.
                let (this, caller) = (self.clone(), caller.clone());
                let done = tokio::spawn(async move { this.cancel_tool(&caller, arguments).await });
                done.await
                    .unwrap_or_else(|error| Err(Failure::internal(error)))
            }
            _ => Err(Failure::internal(format!("There is no tool {name}."))),
        }
    }

    /// `None` when there is no such thread, or it is deleted.
    async fn shell(&self, thread_id: &ThreadId) -> Result<Option<ThreadShell>, Failure> {
        let shells = self.services().shells.get();
        let shells = shells.ok_or_else(Failure::unavailable)?;
        let found = shells.thread_shells(std::slice::from_ref(thread_id)).await;
        let found = found.map_err(|error| {
            tracing::warn!(%thread_id, %error, "could not read the thread of a tool's caller");
            Failure::unavailable()
        })?;
        Ok(found.into_iter().next())
    }

    async fn thread(
        &self,
        thread_id: &ThreadId,
        fields: &[RecordField],
        filter: RecordFilter,
    ) -> Result<ThreadRecords, Failure> {
        let records = self.records().of(thread_id, fields, filter).await;
        records.map_err(|error| {
            Failure::internal(format!("Unable to read thread {thread_id}: {error}"))
        })
    }

    /// The caller's thread with only its active runs: long threads hold
    /// thousands (`loadCallerRecords`).
    async fn caller_thread(&self, caller: &ToolCaller) -> Result<ThreadRecords, Failure> {
        let filter = RecordFilter {
            run_statuses: Some(vec![
                RunStatus::Preparing,
                RunStatus::Starting,
                RunStatus::Running,
                RunStatus::Waiting,
            ]),
            ..RecordFilter::default()
        };
        self.thread(&caller.thread_id, &[RecordField::Runs], filter)
            .await
    }

    /// Dispatches to the end, also when the agent takes its call back.
    async fn send_whole(&self, command: ClientCommand) -> Result<Dispatched, DispatchError> {
        self.send_with(command, DispatchOptions::default()).await
    }

    async fn send_with(
        &self,
        command: ClientCommand,
        options: DispatchOptions,
    ) -> Result<Dispatched, DispatchError> {
        let command = Command::from(command);
        let dispatcher = self.services().dispatcher.get().clone();
        let sent = command.clone();
        let done = tokio::spawn(async move { dispatcher.dispatch(sent, options).await });
        done.await.unwrap_or_else(|error| {
            Err(DispatchError::failed(&command, talia_kernel::cause(error)))
        })
    }

    /// The request id of a call, or one nobody else uses.
    fn request_key(&self, sent: Option<String>) -> String {
        sent.unwrap_or_else(|| self.services().env.get().uuids.v4())
    }
}
