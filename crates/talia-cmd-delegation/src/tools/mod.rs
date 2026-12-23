//! The tools agents delegate with: `delegate_task`, `task_status` and
//! `task_cancel` (`mcp/OrchestratorMcpService.ts`). They answer and refuse in
//! upstream's words and know nothing of the protocol that carries the call.

use async_trait::async_trait;
use serde_json::{Map, Value};
use talia_kernel::{
    AgentCaller, AgentToolFailure, Cause, CreatedThread, CreatedThreadTarget, DelegatedTasks,
    DelegatedWork, DispatchError, DispatchOptions, Dispatched, RecordFilter,
};
use talia_model::*;
use talia_prims::ids;
use talia_rules as rules;

use crate::Delegation;
use crate::stop::Stop;

mod arguments;
mod cancel;
mod capabilities;
mod create;
mod delegate;
mod folder;
mod launch;
mod modes;
mod provider;
mod remote;
mod status;
mod target;
mod work;

/// The command a call dispatches, the same when the call is repeated with its
/// request id (`stableCommandId`).
fn command_id(
    caller: &AgentCaller,
    operation: &str,
    request_key: &str,
) -> Result<CommandId, AgentToolFailure> {
    let parts = [&caller.request_namespace, operation, request_key];
    CommandId::new(ids::join("command:mcp", &parts)).map_err(internal)
}

fn refusal(code: &'static str, message: impl Into<String>) -> AgentToolFailure {
    let message = message.into();
    AgentToolFailure { code, message }
}

fn internal(error: impl std::fmt::Display) -> AgentToolFailure {
    refusal("orchestration_error", error.to_string())
}

/// The operation needs something this server should have and has not.
fn missing() -> AgentToolFailure {
    internal("The operation could not be completed.")
}

/// Which helper an agent's Stop may not reach (`OrchestratorMcpService.ts:4452-4460`).
fn left_running(error: &DispatchError) -> Option<AgentToolFailure> {
    let DispatchError::AboveModeLimit {
        thread_id,
        mode,
        runtime_mode,
        interaction_mode,
        ..
    } = error
    else {
        return None;
    };
    let code = match *mode {
        "runtime" => "runtime_mode_escalation_denied",
        _ => "interaction_mode_escalation_denied",
    };
    let (runtime, interaction) = (runtime_mode.as_str(), interaction_mode.as_str());
    let why = format!(
        "Thread {thread_id} now runs in {runtime}/{interaction} mode, above this caller's."
    );
    Some(refusal(code, why))
}

fn may_orchestrate(caller: &AgentCaller) -> Result<(), AgentToolFailure> {
    if caller.may_orchestrate {
        return Ok(());
    }
    let why = "This MCP credential does not grant orchestration capabilities.";
    Err(refusal("capability_denied", why))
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

#[async_trait]
impl DelegatedTasks for Delegation {
    async fn work_result(
        &self,
        thread_id: &ThreadId,
        run: &Run,
        anchor: Option<&Run>,
    ) -> Result<DelegatedWork, Cause> {
        let result = self.work_result_of(thread_id, run, anchor).await;
        result.map_err(talia_kernel::cause)
    }

    async fn stop_delegated_tasks(
        &self,
        thread_id: &ThreadId,
        command_id: CommandId,
        reason: String,
        limit: (RuntimeMode, ProviderInteractionMode),
    ) -> Result<(), AgentToolFailure> {
        // The caller may be one of those helpers: its own end must not leave the
        // others running.
        let (this, thread) = (self.clone(), thread_id.clone());
        let done = tokio::spawn(async move {
            let stop = Stop {
                command_id,
                reason: Some(reason),
                mode_limit: Some(limit),
            };
            this.stop_tasks(&thread, &stop, None).await
        });
        let stopped = done.await.map_err(internal)?;
        stopped.map_err(|error| {
            left_running(&error).unwrap_or_else(|| {
                refusal(
                    "orchestration_error",
                    format!("Unable to stop thread {thread_id}."),
                )
            })
        })
    }

    async fn capabilities(
        &self,
        caller: Option<&Thread>,
        runtime_mode: RuntimeMode,
        interaction_mode: ProviderInteractionMode,
        arguments: Map<String, Value>,
    ) -> Result<Value, AgentToolFailure> {
        self.capabilities_of(caller, runtime_mode, interaction_mode, arguments)
            .await
    }

    async fn launch_selection(
        &self,
        caller: Option<&Thread>,
        caller_runtime_mode: RuntimeMode,
        requested: ModelSelection,
        folder: Option<&str>,
    ) -> Result<ModelSelection, AgentToolFailure> {
        self.selection_for_launch(caller, caller_runtime_mode, requested, folder)
            .await
    }

    async fn created_thread(
        &self,
        request: CreatedThread<'_>,
    ) -> Result<CreatedThreadTarget, AgentToolFailure> {
        self.created_thread_target(request).await
    }

    async fn delegate(
        &self,
        caller: &AgentCaller,
        arguments: Map<String, Value>,
    ) -> Result<Value, AgentToolFailure> {
        may_orchestrate(caller)?;
        self.delegate_task(caller, arguments).await
    }

    async fn status(
        &self,
        caller: &AgentCaller,
        task_id: &NodeId,
    ) -> Result<Value, AgentToolFailure> {
        may_orchestrate(caller)?;
        let read = self.read_task(caller, task_id, false, true).await?;
        Ok(read.answer)
    }

    async fn cancel(
        &self,
        caller: &AgentCaller,
        arguments: Map<String, Value>,
    ) -> Result<Value, AgentToolFailure> {
        may_orchestrate(caller)?;
        // Half a cancel would leave work running that nobody asks about.
        let (this, caller) = (self.clone(), caller.clone());
        let done = tokio::spawn(async move { this.cancel_tool(&caller, arguments).await });
        done.await.unwrap_or_else(|error| Err(internal(error)))
    }
}

impl Delegation {
    /// `None` when there is no such thread, or it is deleted.
    async fn shell(&self, thread_id: &ThreadId) -> Result<Option<ThreadShell>, AgentToolFailure> {
        let shells = self.services().shells.get();
        let shells = shells.ok_or_else(missing)?;
        let found = shells.thread_shells(std::slice::from_ref(thread_id)).await;
        let found = found.map_err(|error| {
            tracing::warn!(%thread_id, %error, "could not read the thread of a tool's caller");
            missing()
        })?;
        Ok(found.into_iter().next())
    }

    async fn thread(
        &self,
        thread_id: &ThreadId,
        fields: &[RecordField],
        filter: RecordFilter,
    ) -> Result<ThreadRecords, AgentToolFailure> {
        let records = self.records().of(thread_id, fields, filter).await;
        records.map_err(|error| internal(format!("Unable to read thread {thread_id}: {error}")))
    }

    /// The caller's thread with only its active runs: long threads hold
    /// thousands (`loadCallerRecords`).
    async fn caller_thread(&self, caller: &AgentCaller) -> Result<ThreadRecords, AgentToolFailure> {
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
