//! `t3_thread_interrupt` (`OrchestratorMcpService.interruptThread`): stops the
//! turn a thread is running, or with `stop` the thread's work.

use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{Map, Value, json};
use talia_app::Want;
use talia_kernel::{DelegatedTasks, DispatchError, Dispatched, RecordFilter};
use talia_model::{CommandId, RecordField, Run, RunStatus, ThreadId};
use talia_prims::ids;
use talia_provider::McpCapability;

use super::{Services, output};
use crate::caller::Caller;
use crate::tool::{Tool, ToolCall, ToolError, ToolOutput};
use crate::tools::access::{
    Calling, DispatchFailure, dispatch_failure, id_argument, text, unavailable,
};
use crate::tools::routed::refused as refused_call;

pub(super) struct Interrupt {
    pub services: Arc<Services>,
    /// Stops what the thread had delegated. Absent where nothing delegates.
    pub delegated: Want<dyn DelegatedTasks>,
}

#[async_trait]
impl Tool for Interrupt {
    fn is_available(&self) -> bool {
        let services = &self.services;
        services.reads.get().is_some() && services.dispatcher.get().is_some()
    }

    async fn call(&self, call: ToolCall) -> Result<ToolOutput, ToolError> {
        self.interrupt(&call.caller, &call.arguments).await
    }
}

fn is_terminal(status: RunStatus) -> bool {
    matches!(
        status,
        RunStatus::Completed
            | RunStatus::Failed
            | RunStatus::Cancelled
            | RunStatus::Interrupted
            | RunStatus::RolledBack
    )
}

/// The run a stop interrupted, from its own events. Stop also holds queued
/// runs and marks runs it could not interrupt, with no provider turn.
fn interrupted_run(dispatched: &Dispatched) -> Option<Value> {
    { dispatched.events.iter() }
        .filter_map(|stored| serde_json::to_value(&stored.event).ok())
        .find(|event| {
            let kind = text(event, "type");
            let payload = &event["payload"];
            (kind == Some("run.updated") && text(payload, "status") == Some("interrupted"))
                || (kind == Some("turn-item.updated")
                    && text(payload, "type") == Some("run_interrupt_request")
                    && !payload["providerTurnId"].is_null())
        })
        .map(|event| event["runId"].clone())
}

fn not_interruptible(run: &str) -> ToolError {
    ToolError::orchestrator(
        "thread_not_interruptible",
        format!("Run {run} is not currently interruptible."),
    )
}

fn unable(message: String) -> ToolError {
    ToolError::orchestrator("orchestration_error", message)
}

fn answer(thread: &str, run: &Value, status: &str) -> ToolOutput {
    let result = json!({ "threadId": thread, "runId": run, "status": status });
    output("t3_thread_interrupt", &result)
}

impl Interrupt {
    async fn send(
        &self,
        calling: &Calling,
        command: Value,
        thread: &str,
        refused: impl Fn(&DispatchError) -> ToolError,
    ) -> Result<Dispatched, ToolError> {
        match self.services.dispatch(calling, command).await {
            Ok(dispatched) => Ok(dispatched),
            Err(DispatchFailure::Refused(error)) => {
                tracing::warn!(%thread, %error, "an agent could not stop a thread");
                Err(refused(&error))
            }
            Err(failure) => Err(failure.into()),
        }
    }

    async fn interrupt(
        &self,
        caller: &Arc<Caller>,
        arguments: &Map<String, Value>,
    ) -> Result<ToolOutput, ToolError> {
        let services = &self.services;
        let named = id_argument(arguments, "threadId").unwrap_or_default();
        let calling = services.writing_caller(caller, Some(named)).await?;
        if !caller.may(McpCapability::Orchestration) {
            return Err(ToolError::orchestrator(
                "capability_denied",
                "This MCP credential does not grant orchestration capabilities.",
            ));
        }
        let id = match ThreadId::try_from(named.to_owned()) {
            Ok(id) if services.shell(named).await.map_err(unavailable)?.is_some() => id,
            _ => {
                let message = format!("Thread {named} was not found.");
                return Err(services.not_found(caller, named, &message).await);
            }
        };
        let key = match id_argument(arguments, "clientRequestId") {
            Some(key) => key.to_owned(),
            None => services.env.get().uuids.v4().to_string(),
        };
        let reason = arguments.get("reason").and_then(Value::as_str);
        let reason = reason.map_or_else(
            || "Stopped by an agent".to_owned(),
            |reason| format!("Stopped by an agent: {reason}"),
        );
        let command_id = |operation: &str| {
            let parts = [caller.namespace(), operation, &key];
            ids::join("command:mcp", &parts)
        };

        if arguments.get("stop") == Some(&Value::Bool(true)) {
            let stop_id = command_id("thread-stop");
            // Its delegated tasks are stopped below, under the caller's modes:
            // the command itself would stop helpers the caller may not.
            let command = json!({
                "type": "thread.stop",
                "commandId": stop_id,
                "threadId": id,
                "reason": reason,
                "stopDelegatedTasks": false,
            });
            // Its user may raise it between the first check and the one under
            // its lock (`OrchestratorMcpService.ts:4446-4461`).
            let refused = |error: &DispatchError| match error {
                DispatchError::AboveModeLimit {
                    thread_id,
                    mode,
                    runtime_mode,
                    interaction_mode,
                    ..
                } => ToolError::orchestrator(
                    &format!("{mode}_mode_escalation_denied"),
                    format!(
                        "Thread {thread_id} now runs in {}/{} mode, above this caller's.",
                        runtime_mode.as_str(),
                        interaction_mode.as_str()
                    ),
                ),
                _ => unable(format!("Unable to stop thread {named}.")),
            };
            let dispatched = self.send(&calling, command, named, refused).await?;
            if let Some(delegated) = self.delegated.get() {
                let command_id = CommandId::new(stop_id).map_err(unavailable)?;
                let limit = (calling.runtime_mode, calling.interaction_mode);
                let stopped = delegated.stop_delegated_tasks(&id, command_id, reason, limit);
                stopped.await.map_err(refused_call)?;
            }
            return Ok(match interrupted_run(&dispatched) {
                Some(run) => answer(named, &run, "interrupt_requested"),
                None => answer(named, &Value::Null, "no_active_run"),
            });
        }

        let filter = RecordFilter::default();
        let fields = [RecordField::Runs];
        let records = services.reads()?.thread_records(&id, &fields, filter).await;
        let runs: Vec<Run> = records.map_err(unavailable)?.runs;
        let asked = id_argument(arguments, "runId");
        let explicit = match asked {
            Some(asked) => {
                let found = runs.iter().find(|run| run.id.as_str() == asked);
                Some(found.ok_or_else(|| {
                    ToolError::orchestrator(
                        "run_not_found",
                        format!("Run {asked} does not belong to thread {named}."),
                    )
                })?)
            }
            None => None,
        };
        let refused = |error: &DispatchError| match error {
            DispatchError::AboveModeLimit { .. } => dispatch_failure(error),
            _ => {
                let reason = talia_rules::user_facing_error(error);
                let reason = reason.unwrap_or_else(|| error.to_string());
                unable(format!("Unable to interrupt thread {named}: {reason}"))
            }
        };
        if let Some(run) = explicit {
            if is_terminal(run.status) {
                let status = json!(run.status);
                let status = status.as_str().unwrap_or_default();
                return Ok(answer(named, &json!(run.id), status));
            }
            if run.status == RunStatus::Queued {
                let command = json!({
                    "type": "queued-run.cancel",
                    "commandId": command_id("thread-interrupt"),
                    "threadId": id,
                    "runId": run.id,
                });
                self.send(&calling, command, named, refused).await?;
                return Ok(answer(named, &json!(run.id), "interrupt_requested"));
            }
        }
        let active = runs.iter().filter(|run| talia_rules::is_active_run(run));
        let Some(active) = active.max_by_key(|run| run.ordinal) else {
            return match asked {
                Some(asked) => Err(not_interruptible(asked)),
                None => Ok(answer(named, &Value::Null, "no_active_run")),
            };
        };
        if let Some(run) = explicit
            && run.id != active.id
        {
            return Err(not_interruptible(run.id.as_str()));
        }
        let command = json!({
            "type": "run.interrupt",
            "commandId": command_id("thread-interrupt"),
            "threadId": id,
            "runId": active.id,
            "reason": reason,
        });
        self.send(&calling, command, named, refused).await?;
        Ok(answer(named, &json!(active.id), "interrupt_requested"))
    }
}
