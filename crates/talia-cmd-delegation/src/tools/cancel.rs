//! `task_cancel`: stops the child and what works for it, and drops the wake its
//! end would have sent.

use futures_util::future::BoxFuture;
use serde_json::{Map, Value, json};
use talia_contracts::{
    OrchestrationV2CommandDelegatedTaskCompletionDeliveryDispose as Dispose,
    OrchestrationV2CommandQueuedRunCancel as CancelQueued,
    OrchestrationV2CommandSubagentStop as StopSubagent,
};
use talia_kernel::{AgentCaller, AgentToolFailure, DispatchError, DispatchOptions, RecordFilter};
use talia_model::*;
use talia_rules::WorkStatus;

use super::arguments::CancelTask;
use super::status::{Status, TaskRead};
use super::{command_id, internal, latest_active_run, missing, modes, refusal, told};
use crate::Delegation;
use crate::plan::delivery_state;
use crate::stop::Stop;
use crate::support::value;

type Delivery = talia_contracts::OrchestrationV2DelegatedCompletionTaskDeliveryState;

/// One cancel of one task.
struct Cancel<'a> {
    caller: &'a AgentCaller,
    task: Subagent,
    read: TaskRead,
    child_id: ThreadId,
    key: String,
    reason: String,
    /// The caller's own modes.
    limit: (RuntimeMode, ProviderInteractionMode),
}

/// Upstream's `agentStopReason`: without a reason a Stop reads as the user's.
fn stop_reason(reason: Option<&str>) -> String {
    match reason {
        None => "Stopped by an agent".to_owned(),
        Some(reason) => format!("Stopped by an agent: {reason}"),
    }
}

/// The user raised a thread above the caller's modes after it was checked.
fn raised(error: &DispatchError) -> Option<AgentToolFailure> {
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
        "Thread {thread_id} now runs in {runtime}/{interaction} mode, above this thread's; its user changed it while the task was being cancelled."
    );
    Some(refusal(code, why))
}

impl Delegation {
    pub(super) async fn cancel_tool(
        &self,
        caller: &AgentCaller,
        arguments: Map<String, Value>,
    ) -> Result<Value, AgentToolFailure> {
        let input = CancelTask::read(arguments)?;
        let read = self.read_task(caller, &input.task_id, false, false).await?;
        let key = input.client_request_id.as_ref().map(ToString::to_string);
        let Some(child_id) = read.child_thread_id.clone() else {
            let Some(tasks) = self.services().remote_tasks.get() else {
                return Err(missing());
            };
            let task = self.task(caller, &input.task_id).await?;
            let reason = input.reason.as_deref();
            return tasks.cancel(caller, &task, reason, key.as_deref()).await;
        };
        let key = self.request_key(key);
        let parent = self.thread(&caller.thread_id, &[], RecordFilter::default());
        let parent = parent.await?.thread;
        let limit = (parent.runtime_mode, parent.interaction_mode);
        // Every thread is checked before anything is stopped.
        self.may_stop(&child_id, limit).await?;
        let cancel = Cancel {
            caller,
            task: self.task(caller, &input.task_id).await?,
            read,
            child_id,
            key,
            reason: stop_reason(input.reason.as_deref()),
            limit,
        };
        let status = self.cancel(&cancel).await?;
        Ok(json!({ "taskId": input.task_id, "status": status }))
    }

    /// Cancelling writes to the child and to every task under it, which their
    /// user may have raised above the caller's modes (`assertStoppable`).
    fn may_stop<'a>(
        &'a self,
        thread_id: &'a ThreadId,
        limit: (RuntimeMode, ProviderInteractionMode),
    ) -> BoxFuture<'a, Result<(), AgentToolFailure>> {
        Box::pin(async move {
            if let Some(shell) = self.shell(thread_id).await? {
                let instance = &shell.provider_instance_id;
                modes::runtime_mode(limit.0, Some(shell.runtime_mode), instance, &[])?;
                modes::interaction_mode(limit.1, Some(shell.interaction_mode))?;
            }
            let children = self.services().reads.get();
            let children = children.app_owned_children(thread_id).await;
            for child in children.map_err(internal)? {
                self.may_stop(&child, limit).await?;
            }
            Ok(())
        })
    }

    async fn cancel(&self, cancel: &Cancel<'_>) -> Result<&'static str, AgentToolFailure> {
        let status = cancel.read.status;
        let task_id = &cancel.task.id;
        if status.is_terminal() {
            // The child can still work for another turn, so it is stopped too.
            self.stop_task(cancel).await?;
            let cancelled = self.cancel_orphan(cancel).await?;
            self.dispose(cancel).await?;
            let status = if cancelled { Status::Cancelled } else { status };
            return Ok(status.as_str());
        }
        let child_id = &cancel.child_id;
        let child = self.thread(child_id, &[RecordField::Runs], RecordFilter::default());
        let child = child.await?;
        let is_queued = child.runs.iter().any(|run| {
            run.status == RunStatus::Queued
                && (value(&run.delegated_task_id) == Some(task_id) || cancel.began_with(&run.id))
        });
        let waits = cancel.read.answer["workState"] == "waiting_for_children";
        if !waits && !is_queued && latest_active_run(&child.runs).is_none() {
            if self.cancel_orphan(cancel).await? {
                return Ok("cancelled");
            }
            let why = format!("Delegated task {task_id} has no interruptible child run.");
            return Err(refusal("task_not_cancellable", why));
        }
        self.stop_task(cancel).await?;
        if let Err(error) = self.dispose(cancel).await {
            tracing::warn!(%task_id, %error, "a cancelled task may still wake its parent");
        }
        Ok("cancel_requested")
    }

    async fn stop_task(&self, cancel: &Cancel<'_>) -> Result<(), AgentToolFailure> {
        let (caller, task_id) = (cancel.caller, &cancel.task.id);
        let child_id = &cancel.child_id;
        let stop = Stop {
            command_id: command_id(caller, "cancel-task", &cancel.key)?,
            reason: Some(cancel.reason.clone()),
            mode_limit: Some(cancel.limit),
        };
        let stopped = self
            .cancel_task(&caller.thread_id, task_id, child_id, &stop)
            .await;
        stopped.map_err(|error| {
            raised(&error).unwrap_or_else(|| {
                let why = told(&error);
                let why = format!("Unable to stop delegated task {task_id}: {why}");
                refusal("task_not_cancellable", why)
            })
        })?;

        // Stop keeps the queue for later. A cancelled task loses its turns there,
        // also the messages the parent sent.
        let filter = RecordFilter {
            message_roles: Some(vec!["user"]),
            ..RecordFilter::default()
        };
        let fields = [RecordField::Runs, RecordField::Messages];
        let child = self.child_records(child_id, &fields, filter).await?;
        for run in &child.runs {
            let from_parent = child.messages.iter().any(|message| {
                message.id == run.user_message_id
                    && value(&message.sender_thread_id) == Some(&caller.thread_id)
            });
            let is_own = value(&run.delegated_task_id) == Some(task_id)
                || cancel.began_with(&run.id)
                || from_parent;
            if run.status != RunStatus::Queued || !is_own {
                continue;
            }
            let operation = format!("cancel-task-queued-run:{}", run.id);
            let command = ClientCommand::QueuedRunCancel(CancelQueued {
                r#type: Default::default(),
                command_id: command_id(caller, &operation, &cancel.key)?,
                thread_id: child_id.clone(),
                run_id: run.id.clone(),
            });
            let options = DispatchOptions {
                mode_limit: Some(cancel.limit),
                ..DispatchOptions::default()
            };
            let sent = self.send_with(command, options).await;
            sent.map_err(|error| raised(&error).unwrap_or_else(|| internal(error)))?;
        }
        Ok(())
    }

    /// A follow-up that lost its child's run goes on running in the parent, while
    /// its status comes from the child's last run. Stop on the parent ends it.
    async fn cancel_orphan(&self, cancel: &Cancel<'_>) -> Result<bool, AgentToolFailure> {
        let (caller, task) = (cancel.caller, &cancel.task);
        let Some(run_id) = task.run_id.clone().filter(|_| task.status.is_work_active()) else {
            return Ok(false);
        };
        let command = ClientCommand::SubagentStop(StopSubagent {
            r#type: Default::default(),
            command_id: command_id(caller, "cancel-task-orphan", &cancel.key)?,
            thread_id: caller.thread_id.clone(),
            run_id,
            subagent_id: task.id.clone(),
        });
        self.send_whole(command).await.map_err(internal)?;
        let task = self.task(caller, &task.id).await?;
        Ok(task.status == talia_contracts::OrchestrationV2SubagentStatus::Cancelled)
    }

    async fn dispose(&self, cancel: &Cancel<'_>) -> Result<(), AgentToolFailure> {
        let (caller, task) = (cancel.caller, &cancel.task);
        if delivery_state(task) == Some(Delivery::Disposed) {
            return Ok(());
        }
        let operation = "cancel-task-completion-delivery";
        let command = ClientCommand::DelegatedTaskCompletionDeliveryDispose(Dispose {
            r#type: Default::default(),
            command_id: command_id(caller, operation, &cancel.key)?,
            parent_thread_id: caller.thread_id.clone(),
            task_id: task.id.clone(),
        });
        let sent = self.send_whole(command).await;
        sent.map(drop).map_err(|error| {
            let (task_id, why) = (&task.id, told(&error));
            internal(format!(
                "Unable to dispose delegated task {task_id} completion delivery: {why}"
            ))
        })
    }
}

impl Cancel<'_> {
    fn began_with(&self, run: &RunId) -> bool {
        self.read.answer["childRunId"] == run.as_str()
    }
}
