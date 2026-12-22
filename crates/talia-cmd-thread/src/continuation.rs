//! `thread.metadata.update` with a `continuation` (`metadataUpdateContinuation`
//! and the same case of `dispatchOnce`): an agent moved its own thread, the
//! move ends its turn, and the follow-up is a message in the same command, so
//! that neither happens without the other.

use serde_json::{Value, json};
use talia_contracts::OrchestrationV2CommandThreadMetadataUpdate as MetadataUpdate;
use talia_kernel::{Decide, DispatchError, RecordFilter, cause};
use talia_model::{ClientCommand, Command, RecordField, RunId, RunStatus, TurnItem};

use crate::Services;
use crate::helpers::{refuse, value};
use crate::mutation::{self, Origin};

const RESUMED: &str = "Handoff succeeded. You're in the new worktree. If work remains, continue here. Otherwise, confirm the move and stop.";

pub(crate) async fn mutate(
    services: &Services,
    cx: &mut Decide<'_>,
    command: &Command,
    client: &ClientCommand,
    update: &MetadataUpdate,
) -> Result<(), DispatchError> {
    let message = match value(&update.continuation) {
        Some(continuation) => message(cx, command, update, continuation).await?,
        None => None,
    };
    mutation::mutate(services, cx, command, client, Origin::Client).await?;
    if let Some(message) = message {
        cx.nested(&Command::from(message)).await?;
    }
    Ok(())
}

/// The message that follows the move, if one still should.
async fn message(
    cx: &Decide<'_>,
    command: &Command,
    update: &MetadataUpdate,
    continuation: &impl serde::Serialize,
) -> Result<Option<ClientCommand>, DispatchError> {
    let thread_id = command.thread_id();
    let given =
        serde_json::to_value(continuation).map_err(|error| cx.fail(command, cause(error)))?;
    let mut message = json!({
        "type": "message.dispatch",
        "commandId": update.command_id,
        "threadId": thread_id,
        "messageId": given["messageId"],
        "attachments": [],
        "dispatchMode": { "type": "queue_after_active" },
        "createdBy": "agent",
    });
    let Value::Object(fields) = &mut message else {
        return Err(refuse(cx, command, "not a message"));
    };
    if let Some(text) = given.get("text") {
        fields.insert("text".into(), text.clone());
        fields.insert("creationSource".into(), json!("mcp"));
    } else {
        let resume = given["resumeRunId"].as_str().unwrap_or_default();
        fields.insert("text".into(), json!(RESUMED));
        fields.insert("creationSource".into(), json!("server"));
        fields.insert("senderThreadId".into(), json!(thread_id));
        fields.insert(
            "notification".into(),
            json!({
                "source": { "kind": "system" },
                "outcome": "updated",
                "summary": "Resumed thread",
                "sourceRunId": resume,
            }),
        );
        let filter = RecordFilter {
            run_statuses: Some(vec![
                RunStatus::Preparing,
                RunStatus::Starting,
                RunStatus::Running,
                RunStatus::Waiting,
            ]),
            ..Default::default()
        };
        let records = cx.records(thread_id, &[RecordField::Runs], filter).await?;
        let run = records.runs.iter().find(|run| {
            matches!(
                run.status,
                RunStatus::Preparing
                    | RunStatus::Starting
                    | RunStatus::Running
                    | RunStatus::Waiting
            )
        });
        // A late workspace change would detach the replacement run's session.
        if run.is_some_and(|run| run.id.as_str() != resume) {
            let why = "Another run took over the thread during the worktree handoff.";
            return Err(refuse(cx, command, why));
        }
        let Some(run) =
            run.filter(|run| run.status == RunStatus::Running && run.provider_thread_id.is_some())
        else {
            return Ok(None);
        };
        if stop_reached(cx, command, &run.id).await? {
            return Ok(None);
        }
        fields.insert("modelSelection".into(), json!(run.model_selection));
        if let Some(schema) = value(&run.output_schema) {
            fields.insert("outputSchema".into(), json!(schema));
        }
    }
    serde_json::from_value(message)
        .map(Some)
        .map_err(|error| cx.fail(command, cause(error)))
}

/// Stop leaves a mark in the thread; the run may still read as running
/// (`stopReachedRun`).
async fn stop_reached(
    cx: &Decide<'_>,
    command: &Command,
    run_id: &RunId,
) -> Result<bool, DispatchError> {
    let filter = RecordFilter {
        turn_item_types: Some(vec!["run_interrupt_request"]),
        turn_item_run_id: Some(run_id.clone()),
        ..Default::default()
    };
    let records = cx
        .records(command.thread_id(), &[RecordField::TurnItems], filter)
        .await?;
    Ok(records.turn_items.iter().any(|item| {
        matches!(item, TurnItem::RunInterruptRequest(mark)
            if mark.status != talia_contracts::OrchestrationV2TurnItemStatus::Cancelled
                && mark.run_id.as_ref() == Some(run_id))
    }))
}
