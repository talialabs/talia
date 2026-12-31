//! A queued message is rewritten (`dispatchQueuedRunEdit`,
//! `Orchestrator.ts:14612-14775`).

use talia_contracts::OrchestrationV2CommandQueuedRunEdit as Edit;
use talia_kernel::{Decide, DispatchError, EffectRequest, RecordFilter};
use talia_model::*;
use talia_prims::js;
use talia_rules as rules;

use super::{is_automatic, message_of, queued};
use crate::queue::run_updated;
use crate::refuse::{failed, value};
use crate::{Services, goals, steer};

pub(super) async fn run(
    services: &Services,
    cx: &mut Decide<'_>,
    command: &Command,
    edit: &Edit,
) -> Result<(), DispatchError> {
    let id = &edit.run_id;
    if js::trim(&edit.text).is_empty() {
        let why = format!("Queued run {id} cannot be edited to an empty message.");
        return Err(failed(cx, command, why));
    }
    let filter = RecordFilter {
        turn_item_types: Some(vec!["user_message"]),
        message_roles: Some(vec!["user"]),
        ..Default::default()
    };
    let fields = [
        RecordField::Runs,
        RecordField::Messages,
        RecordField::TurnItems,
    ];
    let records = cx.records(&edit.thread_id, &fields, filter).await?;
    let run = queued(cx, command, &records, id, "Run")?;
    let Some(message) = message_of(&records, run) else {
        let why = format!("Queued run {id} has no user message.");
        return Err(failed(cx, command, why));
    };
    if is_automatic(message) {
        let why = "Automatic completion deliveries cannot be edited.";
        return Err(failed(cx, command, why));
    }
    // The agent text and the shown text of a guest's message stay the guest's.
    if value(&message.context).is_some_and(|context| value(&context.guest).is_some()) {
        let why = "A guest's message cannot be edited. Cancel it instead.";
        return Err(failed(cx, command, why));
    }
    let chosen = value(&edit.model_selection);
    let selection = chosen.unwrap_or_else(|| rules::queued_run_model_selection(&records, run));
    let files = value(&edit.attachments).unwrap_or(&message.attachments);
    let content = (edit.text.as_str(), files.as_slice());
    goals::ensure_supported(services, cx, command, content, &selection.instance_id).await?;
    let is_command = rules::is_slash_command(&edit.text, files);
    if let Some(schema) = value(&run.output_schema) {
        let schema = serde_json::Value::Object(schema.clone().into_iter().collect());
        let problem = talia_run_output::request_problem(&schema, &edit.text, !files.is_empty());
        if let Some(why) = problem {
            return Err(failed(cx, command, why));
        }
    }

    let now = cx.now();
    let mut updated = run.clone();
    if let Some(chosen) = chosen {
        updated.model_selection = chosen.clone();
        updated.provider_instance_id = chosen.instance_id.clone();
    }
    // What cannot join a running turn waits for one of its own.
    let parked = value(&run.steer_when_ready_run_id).is_some();
    let unparks = parked && (is_command || steer::limit_forbids_parked(cx));
    if unparks {
        updated.steer_when_ready_run_id = None;
    }
    if chosen.is_some() || unparks {
        cx.emit(run_updated(updated, now));
    }

    // Only an accepted guest message names its guest.
    let context = value(&edit.context).cloned().map(|mut context| {
        context.guest = None;
        Some(context)
    });
    let mut edited = message.clone();
    if chosen.is_some() {
        edited.follows_thread_selection = None;
    }
    edited.text.clone_from(&edit.text);
    edited.attachments.clone_from(files);
    if context.is_some() {
        edited.context.clone_from(&context);
    }
    // A client hides a message that tries a run again. With other words it is a new one.
    let says_else = edited.text != message.text
        || edited.attachments != message.attachments
        || value(&edited.context) != value(&message.context);
    if says_else {
        edited.retry_of_run_id = None;
    }
    edited.updated_at = now;
    let emit = |cx: &mut Decide<'_>, body| {
        let mut event = EventDraft::new(edit.thread_id.clone(), now, body)
            .run(run.id.clone())
            .instance(run.provider_instance_id.clone());
        event.node_id = run.root_node_id.clone();
        cx.emit(event);
    };
    emit(cx, EventBody::MessageUpdated(Box::new(edited)));
    // Only a message that was in a turn before has a card.
    let card = records.turn_items.iter().find_map(|item| match item {
        TurnItem::UserMessage(item) if item.message_id == message.id => Some(item),
        _ => None,
    });
    if let Some(card) = card {
        let mut card = card.clone();
        card.text.clone_from(&edit.text);
        card.attachments.clone_from(files);
        if context.is_some() {
            card.context = context;
        }
        if says_else {
            card.retry_of_run_id = None;
        }
        card.updated_at = now;
        let body = EventBody::TurnItemUpdated(Box::new(TurnItem::UserMessage(card)));
        emit(cx, body);
    }

    // Deleting the thread only cleans files it still refers to.
    let kept: Vec<&str> = files.iter().map(file_id).collect();
    let dropped: Vec<String> = { message.attachments.iter() }
        .map(file_id)
        .filter(|id| !kept.contains(id))
        .map(str::to_owned)
        .collect();
    if !dropped.is_empty() {
        let request = EffectRequest::AttachmentCleanup {
            attachment_ids: dropped,
            skip_referenced: Some(true),
        };
        cx.effect(command, "attachment.cleanup", request);
    }
    Ok(())
}

fn file_id(file: &ChatAttachment) -> &str {
    match file {
        ChatAttachment::ChatImageAttachment(file) => &file.id,
        ChatAttachment::ChatFileAttachment(file) => &file.id,
        ChatAttachment::ChatUnknownAttachment(file) => &file.id,
    }
}
