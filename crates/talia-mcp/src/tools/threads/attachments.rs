//! `t3_thread_send_attachments` (`toolkits/attachment`, and
//! `ThreadMessageIntake.makeAttachmentSender`).

use std::fmt::Write as _;
use std::sync::Arc;

use serde_json::{Map, Value, json};
use sha2::{Digest as _, Sha256};
use talia_contracts::{
    OrchestrationV2AppThreadLineageRelationshipToParent as Relationship,
    OrchestrationV2CreationSource as CreationSource,
};
use talia_kernel::{DispatchError, RecordFilter};
use talia_model::{ChatAttachment, CommandId, MessageId, RecordField, RunStatus, ThreadId};
use talia_prims::ids;
use talia_provider::McpCapability;
use talia_web::claims;

use super::send::steerable;
use super::{Services, output};
use crate::caller::Caller;
use crate::tool::{ToolError, ToolOutput};
use crate::tools::access::{DispatchFailure, failed, id_argument, own_or, unavailable};

fn refused(code: &str, message: impl Into<String>) -> ToolError {
    ToolError::orchestrator(code, message.into())
}

/// `stableStringify`: `JSON.stringify` with the keys of each object in order.
fn stable(value: &Value, into: &mut String) {
    match value {
        Value::Array(items) => {
            into.push('[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    into.push(',');
                }
                stable(item, into);
            }
            into.push(']');
        }
        Value::Object(fields) => {
            let mut keys: Vec<&String> = fields.keys().collect();
            keys.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
            into.push('{');
            for (index, key) in keys.iter().enumerate() {
                if index > 0 {
                    into.push(',');
                }
                into.push_str(&talia_json::stringify(&json!(key)));
                into.push(':');
                stable(&fields[*key], into);
            }
            into.push('}');
        }
        other => into.push_str(&talia_json::stringify(other)),
    }
}

/// The id of a message sent under a key: it names the whole request, before
/// claims replace the upload ids.
fn keyed_message_id(command: &str, thread: &str, message: &str, attachments: &[Value]) -> String {
    let mut request = String::new();
    stable(
        &json!([command, thread, message, attachments]),
        &mut request,
    );
    let mut id = "message:mcp:attachments:".to_owned();
    for byte in Sha256::digest(request.as_bytes()) {
        let _ = write!(id, "{byte:02x}");
    }
    id
}

/// Whether the command is surely not committed (`dispatchWasNotAccepted`): a
/// saved message needs its files.
fn was_not_accepted(failure: &DispatchFailure) -> bool {
    match failure {
        DispatchFailure::Refused(error) => !matches!(
            error,
            DispatchError::Dispatch { .. } | DispatchError::EventStream { .. }
        ),
        DispatchFailure::Malformed(_) | DispatchFailure::Unavailable(_) => true,
    }
}

impl Services {
    pub(super) async fn send_attachments(
        &self,
        caller: &Arc<Caller>,
        arguments: &Map<String, Value>,
    ) -> Result<ToolOutput, ToolError> {
        let named = id_argument(arguments, "threadId");
        let named = own_or(caller, named)?;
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
            let message = "The thread was not found.";
            return Err(self.not_found(caller, named, message).await);
        };
        let id = target.id.clone();
        if target.lineage.relationship_to_parent == Some(Relationship::Subagent)
            && target.creation_source == CreationSource::Provider
        {
            let next = match target.lineage.parent_thread_id.as_ref() {
                Some(parent) if Some(parent) == caller.thread_id() => {
                    " It is your own subagent: use your provider's subagent tool if it can still reach it."
                        .to_owned()
                }
                Some(parent) => format!(" To change its work, message its parent thread {parent}."),
                None => String::new(),
            };
            return Err(refused(
                "thread_not_sendable",
                format!(
                    "Nothing was sent: thread {id} is a subagent its provider runs, so it is read-only. Do not send to it again. t3_thread_read shows its work.{next}"
                ),
            ));
        }
        if target.archived_at.is_some() {
            return Err(refused(
                "invalid_request",
                "Unarchive the target thread before sending attachments.",
            ));
        }

        let asked = arguments.get("attachments").and_then(Value::as_array);
        let asked = asked.map(Vec::as_slice).unwrap_or_default();
        let attachments = self.referenced(&id, asked).await?;
        let text = arguments.get("message").and_then(Value::as_str);
        let text = text.unwrap_or_default();
        let key = id_argument(arguments, "clientRequestId");
        let (command_id, message_id) = match key {
            Some(key) => {
                let parts = [caller.namespace(), "thread-send-attachments", key];
                let command = ids::join("command:mcp", &parts);
                let message = keyed_message_id(&command, id.as_str(), text, asked);
                (command, message)
            }
            None => {
                let command = self.new_command_id();
                (command.clone(), command)
            }
        };
        let sent = MessageId::new(&message_id).map_err(unavailable)?;
        // Only the first call needs the pending files.
        let accepted = match (key, self.sink.get(), CommandId::new(&command_id)) {
            (Some(_), Some(sink), Ok(command)) => {
                matches!(sink.receipt(&command).await, Ok(Some(_)))
            }
            _ => false,
        };
        if !accepted {
            self.dispatch_attachments(
                caller,
                &calling,
                &target,
                arguments,
                &command_id,
                &message_id,
                attachments,
            )
            .await?;
        }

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
        let run = run.ok_or_else(|| match accepted {
            true => refused(
                "invalid_request",
                "This clientRequestId was already used for another send. Use a new key for a new message.",
            ),
            false => refused(
                "orchestration_error",
                format!("Unable to send to thread {id}: the message has no run."),
            ),
        })?;
        let result = json!({
            "threadId": id,
            "messageId": message_id,
            "runId": run.id,
            "status": run.status.as_str(),
        });
        Ok(output("t3_thread_send_attachments", &result))
    }

    /// `resolveAttachmentReferences`: a pending upload as it is, and otherwise
    /// the file of the thread that has this id.
    async fn referenced(
        &self,
        thread: &ThreadId,
        asked: &[Value],
    ) -> Result<Vec<Value>, ToolError> {
        let mut stored = Vec::new();
        if !asked.iter().all(claims::is_pending) {
            let fields = [RecordField::Messages];
            let filter = RecordFilter::default();
            let records = self.reads()?.thread_records(thread, &fields, filter).await;
            for message in records.map_err(failed)?.messages {
                for attachment in &message.attachments {
                    stored.push(serde_json::to_value(attachment).map_err(unavailable)?);
                }
            }
        }
        asked
            .iter()
            .map(|attachment| {
                if claims::is_pending(attachment) {
                    return Ok(attachment.clone());
                }
                let own = stored.iter().rev().find(|it| it["id"] == attachment["id"]);
                own.cloned().ok_or_else(|| {
                    refused(
                        "invalid_request",
                        "Attachments must be pending uploads or already belong to the target thread.",
                    )
                })
            })
            .collect()
    }

    /// Claims the uploads for the thread and sends the message with them.
    #[allow(clippy::too_many_arguments)]
    async fn dispatch_attachments(
        &self,
        caller: &Arc<Caller>,
        calling: &crate::tools::access::Calling,
        target: &talia_model::Thread,
        arguments: &Map<String, Value>,
        command_id: &str,
        message_id: &str,
        attachments: Vec<Value>,
    ) -> Result<(), ToolError> {
        let id = &target.id;
        let directory = self.options.get().state_dir.join("attachments");
        let uuids = Arc::clone(&self.env.get().uuids);
        let claimed = claims::claim(&directory, id.as_str(), &attachments, uuids.as_ref()).await;
        let claimed = claimed.map_err(|why| refused("orchestration_error", why))?;
        // A document whose upload left no text gets it now, as upstream's claim
        // does.
        if let Some(texts) = self.texts.get() {
            let files: Vec<ChatAttachment> = claimed
                .attachments
                .iter()
                .filter_map(|file| serde_json::from_value(file.clone()).ok())
                .collect();
            texts.prepare(&files).await;
        }

        let filter = RecordFilter {
            run_statuses: Some(vec![RunStatus::Running]),
            ..RecordFilter::default()
        };
        let fields = [RecordField::Runs, RecordField::ProviderTurns];
        let records = match self.reads() {
            Ok(reads) => { reads.thread_records(id, &fields, filter).await }.map_err(failed),
            Err(error) => Err(error),
        };
        let records = match records {
            Ok(records) => records,
            Err(error) => {
                claims::release(&claimed.paths).await;
                return Err(error);
            }
        };
        let dispatch_mode = match steerable(&records.runs, &records.provider_turns) {
            Some(run) => json!({ "type": "steer_active", "targetRunId": run.id }),
            None => json!({ "type": "start_immediately" }),
        };
        if dispatch_mode["type"] != "steer_active"
            && let Some(worktrees) = self.restore.get()
            && let Err(error) = worktrees.restore(target).await
        {
            claims::release(&claimed.paths).await;
            return Err(refused(
                "thread_not_sendable",
                format!(
                    "Couldn't recreate the missing workspace of thread {id}, so the message was not sent. {error}"
                ),
            ));
        }
        let mut command = json!({
            "type": "message.dispatch",
            "commandId": command_id,
            "threadId": id,
            "messageId": message_id,
            "text": arguments.get("message").and_then(Value::as_str).unwrap_or_default(),
            "attachments": claimed.attachments,
            "dispatchMode": dispatch_mode,
            "deliveryIntent": "auto",
            "createdBy": "agent",
            "creationSource": "mcp",
        });
        match (caller.thread_id(), caller.link()) {
            (Some(own), _) => command["senderThreadId"] = json!(own),
            (None, Some(link)) if link.sender.is_some() => {
                command["linkedSender"] = json!(link.sender);
            }
            _ => {}
        }
        match self.dispatch(calling, command).await {
            Ok(_) => Ok(()),
            Err(error) => {
                if was_not_accepted(&error) {
                    claims::release(&claimed.paths).await;
                }
                Err(error.into())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_files_of_a_message_that_may_be_saved_are_kept() {
        let command_id = CommandId::new("command").unwrap();
        let command_type = "message.dispatch";
        let after = DispatchError::Dispatch {
            command_id: command_id.clone(),
            command_type,
            cause: None,
        };
        assert!(!was_not_accepted(&DispatchFailure::Refused(after)));
        let before = DispatchError::Rejected {
            command_id,
            command_type,
            cause: None,
        };
        assert!(was_not_accepted(&DispatchFailure::Refused(before)));
    }

    /// Computed with upstream's `stableStringify` over the same request.
    #[test]
    fn a_keyed_send_has_upstreams_message_id() {
        let attachment = json!({
            "type": "file",
            "id": "pending-00000000-0000-4000-8000-000000000001-txt",
            "name": "a.txt",
            "mimeType": "text/plain",
            "sizeBytes": 5,
        });
        let command = "command:mcp:ns:thread-send-attachments:files-1";
        assert_eq!(
            keyed_message_id(command, "t-done", "Look. é", &[attachment]),
            "message:mcp:attachments:bd5e5166455aff598465c95d6218f752b9e12ec25655cb837413aeb3ffcca944"
        );
    }
}
