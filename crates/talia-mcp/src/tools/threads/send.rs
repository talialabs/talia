//! `t3_thread_send` (`sendToThread` of `OrchestratorMcpService` and of
//! `ThreadManagementService`).

use std::sync::Arc;

use serde_json::{Map, Value, json};
use talia_contracts::{
    OrchestrationV2AppThreadLineageRelationshipToParent as Relationship,
    OrchestrationV2CreationSource as CreationSource,
};
use talia_kernel::{DispatchError, Dispatched, RecordFilter};
use talia_model::{CommandId, MessageId, RecordField, Run, RunStatus, ThreadId, TurnItem, derive};
use talia_prims::ids;
use talia_provider::McpCapability;
use talia_rules::is_compaction_command;

use super::links::thread_link_for;
use super::{Services, output};
use crate::caller::Caller;
use crate::tool::{ToolError, ToolOutput};
use crate::tools::access::{DispatchFailure, failed, id_argument};

fn refused(code: &str, message: impl Into<String>) -> ToolError {
    ToolError::orchestrator(code, message.into())
}

fn not_sendable(message: impl Into<String>) -> ToolError {
    refused("thread_not_sendable", message)
}

/// `latestSteerableRun`.
pub(super) fn steerable<'a>(
    runs: &'a [Run],
    turns: &[talia_model::ProviderTurn],
) -> Option<&'a Run> {
    let running = |run: &&Run| {
        let attempt = run.active_attempt_id.as_ref();
        run.status == RunStatus::Running
            && attempt.is_some_and(|attempt| {
                turns.iter().any(|turn| {
                    turn.run_attempt_id.as_ref() == Some(attempt)
                        && turn.status.as_str() == "running"
                })
            })
    };
    runs.iter().filter(running).max_by_key(|run| run.ordinal)
}

/// Whether the command's own events hold `wanted`.
fn stored(dispatched: &Dispatched, wanted: impl Fn(&Value) -> bool) -> bool {
    { dispatched.events.iter() }
        .filter_map(|stored| serde_json::to_value(&stored.event).ok())
        .any(|event| wanted(&event))
}

impl Services {
    /// Whether this command id was accepted or refused before.
    async fn received(&self, command_id: &str) -> bool {
        let (Some(sink), Ok(id)) = (self.sink.get(), CommandId::new(command_id)) else {
            return false;
        };
        matches!(sink.receipt(&id).await, Ok(Some(_)))
    }

    pub(super) async fn send_to_thread(
        &self,
        caller: &Arc<Caller>,
        arguments: &Map<String, Value>,
    ) -> Result<ToolOutput, ToolError> {
        let named = id_argument(arguments, "threadId").unwrap_or_default();
        let calling = self.writing_caller(caller, Some(named)).await?;
        if !caller.may(McpCapability::Orchestration) {
            return Err(refused(
                "capability_denied",
                "This MCP credential does not grant orchestration capabilities.",
            ));
        }
        let found = match ThreadId::try_from(named.to_owned()) {
            Ok(id) => self.reads()?.find_thread(&id).await.map_err(failed)?,
            Err(_) => None,
        };
        let Some(target) = found.filter(|thread| thread.deleted_at.is_none()) else {
            let message = format!("Thread {named} was not found.");
            return Err(self.not_found(caller, named, &message).await);
        };
        let id = target.id.clone();
        if target.lineage.relationship_to_parent == Some(Relationship::Subagent)
            && target.creation_source == CreationSource::Provider
        {
            let parent = target.lineage.parent_thread_id.as_ref();
            let next = match parent {
                Some(parent) if Some(parent) == caller.thread_id() => {
                    " It is your own subagent: use your provider's subagent tool if it can still reach it."
                        .to_owned()
                }
                Some(parent) => format!(" To change its work, message its parent thread {parent}."),
                None => String::new(),
            };
            return Err(not_sendable(format!(
                "Nothing was sent: thread {id} is a subagent its provider runs, so it is read-only. Do not send to it again. t3_thread_read shows its work.{next}"
            )));
        }
        let text = id_argument(arguments, "message").unwrap_or_default();
        let fresh = arguments.get("freshContext") == Some(&Value::Bool(true));
        let schema = arguments.get("outputSchema");
        // A fresh send, or one that asks for a result, never joins a running turn.
        let starts_new_turn = fresh || schema.is_some();
        let mode = match arguments.get("mode").and_then(Value::as_str) {
            Some("steer" | "restart") if starts_new_turn => "queue",
            Some(mode) => mode,
            None => "auto",
        };
        if target.archived_at.is_some() {
            return Err(not_sendable(format!(
                "Thread {id} is archived and cannot receive messages."
            )));
        }
        if let Some(schema) = schema
            && let Some(problem) = talia_run_output::request_problem(schema, text, false)
        {
            return Err(refused("invalid_request", problem));
        }
        let steer_into = if mode == "queue" {
            None
        } else {
            let filter = RecordFilter {
                run_statuses: Some(vec![RunStatus::Running]),
                ..RecordFilter::default()
            };
            let fields = [RecordField::Runs, RecordField::ProviderTurns];
            let records = self.reads()?.thread_records(&id, &fields, filter).await;
            let records = records.map_err(failed)?;
            steerable(&records.runs, &records.provider_turns).map(|run| run.id.clone())
        };
        let explicit = matches!(mode, "steer" | "restart");
        let dispatch_mode = match &steer_into {
            Some(run) if !starts_new_turn && (explicit || mode == "auto") => {
                let kind = match mode {
                    "restart" => "restart_active",
                    _ => "steer_active",
                };
                json!({ "type": kind, "targetRunId": run })
            }
            None if explicit => {
                let done = if mode == "steer" {
                    "steered"
                } else {
                    "restarted"
                };
                return Err(not_sendable(format!(
                    "Thread {id} has no running turn that can be {done}. Send with mode: \"auto\" or \"queue\" to start a new turn there."
                )));
            }
            Some(_) => json!({ "type": "queue_after_active" }),
            None if mode == "queue" => json!({ "type": "queue_after_active" }),
            None => json!({ "type": "start_immediately" }),
        };

        let key = match id_argument(arguments, "clientRequestId") {
            Some(key) => key.to_owned(),
            None => self.env.get().uuids.v4().to_string(),
        };
        let parts = [caller.namespace(), "thread-send", &key];
        let command_id = ids::join("command:mcp", &parts);
        let message_id = ids::join("message:mcp", &parts);
        // Turn start would fail on its own after the send reported success; a
        // replay keeps its answer. A live steer and a compaction need no
        // workspace.
        if dispatch_mode["type"] != "steer_active"
            && !is_compaction_command(text, &[])
            && let Some(worktrees) = self.restore.get()
            && let Err(error) = worktrees.restore(&target).await
            && !self.received(&command_id).await
        {
            return Err(not_sendable(format!(
                "Couldn't recreate the missing workspace of thread {id}, so the message was not sent. {error}"
            )));
        }
        let mut command = json!({
            "type": "message.dispatch",
            "commandId": command_id,
            "threadId": id,
            "messageId": message_id,
            "text": text,
            "attachments": [],
            "dispatchMode": dispatch_mode,
            "createdBy": "agent",
            "creationSource": "mcp",
        });
        match (caller.thread_id(), caller.link()) {
            (Some(own), _) => command["senderThreadId"] = json!(own),
            // A linked environment's agent has no thread here; the link names it.
            (None, Some(link)) if link.sender.is_some() => {
                command["linkedSender"] = json!(link.sender);
            }
            _ => {}
        }
        if fresh {
            command["freshContext"] = json!(true);
        }
        if let Some(schema) = schema {
            command["outputSchema"] = schema.clone();
        }
        match mode {
            "auto" => command["deliveryIntent"] = json!("auto"),
            "queue" => command["explicitQueue"] = json!(true),
            _ => {}
        }
        let dispatched = match self.dispatch(&calling, command).await {
            Ok(dispatched) => dispatched,
            Err(DispatchFailure::Refused(error)) => return Err(send_failure(&id, &error)),
            Err(other) => return Err(other.into()),
        };
        // The key alone names the send, so a replay under it would drop a
        // different message unseen.
        let differs = |event: &Value| {
            event["type"] == "message.updated"
                && event["payload"]["id"] == *message_id
                && event["payload"]["text"] != *text
        };
        if dispatched.replayed && stored(&dispatched, differs) {
            return Err(refused(
                "invalid_request",
                format!(
                    "clientRequestId {key} was already used for a different message, so this message was not sent. Use a new clientRequestId."
                ),
            ));
        }

        let missing = || {
            refused(
                "orchestration_error",
                format!(
                    "Message {message_id} was accepted on thread {id} without a durable run projection."
                ),
            )
        };
        let sent = MessageId::new(&message_id).map_err(|_| missing())?;
        let filter = RecordFilter {
            message_ids: Some(vec![sent.clone()]),
            ..RecordFilter::default()
        };
        let fields = [RecordField::Runs, RecordField::Messages];
        let records = self.reads()?.thread_records(&id, &fields, filter).await;
        let records = records.map_err(failed)?;
        let run_id = { records.messages.iter() }
            .find(|message| message.id == sent)
            .and_then(|message| message.run_id.clone());
        let run = { records.runs.iter() }.find(|run| Some(&run.id) == run_id.as_ref());
        let run = run.ok_or_else(missing)?;
        let item_id = derive::user_turn_item(&sent);
        let item = self.reads()?.turn_item(&id, &item_id);
        let item = match item.await.map_err(failed)? {
            Some(TurnItem::UserMessage(item)) => Some(item),
            _ => None,
        };
        if item.is_none() && run.status != RunStatus::Queued {
            return Err(missing());
        }

        let run_id = json!(run.id);
        let restarted = mode == "restart"
            && stored(&dispatched, |event| {
                event["type"] == "turn-item.updated"
                    && event["payload"]["type"] == "run_interrupt_request"
                    && event["payload"]["runId"] != run_id
            });
        let intent = item.as_ref().map(|item| item.input_intent.as_str());
        let delivery = match intent {
            _ if restarted => "restarted",
            None | Some("queued_turn") => "queued",
            Some("turn_start") => "started",
            _ if mode == "restart" => "restarted",
            _ => "steered",
        };
        let environment = self.environment_id().await?;
        let mut result = json!({
            "threadId": id,
            "link": thread_link_for(caller, environment, id.as_str(), &target.title),
            "messageId": message_id,
            "runId": run.id,
            "status": run.status.as_str(),
            "delivery": delivery,
        });
        if let Some(Some(task)) = &run.delegated_task_id {
            result["taskId"] = json!(task);
        }
        // A steer is written as completed at once; only a later completion by
        // the provider says that it was read.
        if delivery == "steered"
            && let Some(item) = &item
        {
            let later = matches!(
                (item.started_at, item.completed_at),
                (Some(started), Some(completed)) if completed > started
            );
            result["read"] = json!(item.status.as_str() == "completed" && later);
        }
        Ok(output("t3_thread_send", &result))
    }
}

fn send_failure(thread: &ThreadId, error: &DispatchError) -> ToolError {
    match error {
        DispatchError::AboveModeLimit { .. } => crate::tools::access::dispatch_failure(error),
        DispatchError::SteerBlockedByQuestion { .. } | DispatchError::SubagentReadOnly { .. } => {
            not_sendable(error.to_string())
        }
        _ => {
            let reason = match error {
                DispatchError::PreviouslyRejected { detail, .. } => detail.clone(),
                _ => talia_rules::user_facing_error(error).unwrap_or_else(|| error.to_string()),
            };
            refused(
                "orchestration_error",
                format!("Unable to send to thread {thread}: {reason}"),
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use talia_kernel::{SinkError, cause};
    use talia_store::rusqlite;

    #[test]
    fn an_agent_reads_what_to_do_about_a_full_database() {
        let full = rusqlite::Error::SqliteFailure(rusqlite::ffi::Error::new(13), None);
        let write = SinkError::Write {
            event_count: 1,
            cause: Some(cause(full)),
        };
        let error = DispatchError::Dispatch {
            command_id: talia_kernel::testing::id("c"),
            command_type: "message.dispatch",
            cause: Some(cause(write)),
        };
        let told = format!(
            "{:?}",
            send_failure(&talia_kernel::testing::id("t"), &error)
        );
        assert!(told.contains("Unable to send to thread t: The T3 Code server could not save"));
    }
}
