//! Messages the server or other agents send: their texts, and whether one is
//! still unread (`NotificationMailbox.ts`, `contracts/orchestrationV2.ts`).

use std::borrow::Cow;
use std::sync::LazyLock;

use regex::Regex;
use talia_contracts::{
    OrchestrationV2Actor as Actor, OrchestrationV2CreationSource as CreationSource,
    OrchestrationV2LinkedSender as LinkedSender,
    OrchestrationV2NotificationSource as NotificationSource, OrchestrationV2TurnItemStatus,
    OrchestrationV2TurnItemUserMessage as UserMessageItem,
    OrchestrationV2UserMessageInputIntent as InputIntent,
};
use talia_model::{
    Message, MessageId, NodeId, RunStatus, ThreadId, ThreadRecords, TurnItem, derive,
};
use talia_prims::js;

use crate::sessions::latest_provider_turn_for_attempt;

/// The text that tells a parent its delegated tasks finished.
#[must_use]
pub fn delegated_completion_text(task_ids: &[NodeId]) -> String {
    let ids: Vec<&str> = task_ids.iter().map(NodeId::as_str).collect();
    match ids.as_slice() {
        [only] => format!(
            "Delegated task finished. Read the result with task_status {{\"taskId\":{}}}",
            quoted(only)
        ),
        _ => format!(
            "Delegated tasks finished. Call task_status once per taskId in [{}]",
            ids.iter()
                .map(|id| quoted(id))
                .collect::<Vec<_>>()
                .join(",")
        ),
    }
}

/// `JSON.stringify` of a string.
fn quoted(text: &str) -> String {
    talia_json::to_string(text).unwrap_or_default()
}

/// What the sender's note and a message reference are made of.
#[derive(Clone, Copy, Debug)]
pub struct Sender<'a> {
    pub created_by: Actor,
    pub creation_source: CreationSource,
    pub scheduled_task_id: Option<&'a str>,
    pub sender_thread_id: Option<&'a ThreadId>,
    pub linked_sender: Option<&'a LinkedSender>,
}

impl<'a> Sender<'a> {
    #[must_use]
    pub fn of_message(message: &'a Message) -> Self {
        Self {
            created_by: message.created_by,
            creation_source: message.creation_source,
            scheduled_task_id: message
                .scheduled_task_id
                .as_ref()
                .and_then(Option::as_ref)
                .map(|id| id.as_str()),
            sender_thread_id: message.sender_thread_id.as_ref().and_then(Option::as_ref),
            linked_sender: message.linked_sender.as_ref().and_then(Option::as_ref),
        }
    }

    #[must_use]
    pub fn of_item(item: &'a UserMessageItem) -> Self {
        Self {
            created_by: item.created_by,
            creation_source: item.creation_source,
            scheduled_task_id: item
                .scheduled_task_id
                .as_ref()
                .and_then(Option::as_ref)
                .map(|id| id.as_str()),
            sender_thread_id: item.sender_thread_id.as_ref().and_then(Option::as_ref),
            linked_sender: item.linked_sender.as_ref().and_then(Option::as_ref),
        }
    }
}

/// A slash command or a skill mention at the start of a prompt.
static LEADING_COMMAND: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^(?:/|\p{Sc}[a-zA-Z0-9:_-]*[a-zA-Z])").ok());

fn starts_with_command(text: &str) -> bool {
    LEADING_COMMAND
        .as_ref()
        .is_some_and(|pattern| pattern.is_match(js::trim_start(text)))
}

/// Who sent a message, in a line the model reads before its text, or the text
/// unchanged when a person typed it. Providers parse slash commands and skill
/// mentions from the start of a prompt, so those stay as sent
/// (`withMessageSenderNote`).
#[must_use]
pub fn with_message_sender_note<'t>(sender: Sender<'_>, text: &'t str) -> Cow<'t, str> {
    let agent = sender.created_by == Actor::Agent;
    let note = if let Some(linked) = sender.linked_sender.filter(|_| agent) {
        Some(format!(
            "[T3 Code: the agent in T3 thread {} on linked environment {} sent this message, not the user.]",
            quoted(linked.thread_id.as_str()),
            quoted(linked.environment_id.as_str()),
        ))
    } else if let Some(thread) = sender.sender_thread_id.filter(|_| agent) {
        Some(format!(
            "[T3 Code: the agent in T3 thread {} sent this message, not the user.]",
            quoted(thread.as_str())
        ))
    } else if let Some(task) = sender.scheduled_task_id {
        Some(format!(
            "[T3 Code: scheduled task {} sent this prompt, not the user typing in this chat.]",
            quoted(task)
        ))
    } else if agent && sender.creation_source == CreationSource::Mcp {
        Some(
            "[T3 Code: this message came through T3 Code's tools, not from the user typing in this chat.]"
                .to_owned(),
        )
    } else {
        None
    };
    match note {
        Some(note) if !starts_with_command(text) => Cow::Owned(if text.is_empty() {
            note
        } else {
            format!("{note}\n\n{text}")
        }),
        _ => Cow::Borrowed(text),
    }
}

/// A stored message or its turn item, as the prompt is built from it.
#[derive(Clone, Copy, Debug)]
pub enum PromptMessage<'a> {
    Message(&'a Message),
    Item(&'a UserMessageItem),
}

/// The shorter text a session that reads threads itself is given instead of the
/// message's own, or `None` to keep it (`withMessageReferences`). The caller
/// has checked that the session prefers references.
#[must_use]
pub fn message_reference(message: PromptMessage<'_>, opens_thread: bool) -> Option<String> {
    let (sender, text, thread_id, has_records) = match message {
        PromptMessage::Message(message) => {
            if let Some(Some(completion)) = &message.delegated_completion {
                return Some(delegated_completion_text(&completion.task_ids));
            }
            (
                Sender::of_message(message),
                &message.text,
                &message.thread_id,
                has_context_records(message.context.as_ref()),
            )
        }
        PromptMessage::Item(item) => (
            Sender::of_item(item),
            &item.text,
            &item.thread_id,
            has_context_records(item.context.as_ref()),
        ),
    };
    // Another thread's message, unless it opens this thread: that one is the
    // thread's task. A thread read returns the text without attached records.
    let from_thread = !opens_thread
        && !has_records
        && sender.created_by == Actor::Agent
        && (sender.sender_thread_id.is_some() || sender.linked_sender.is_some())
        && with_message_sender_note(sender, text) != text.as_str();
    if !from_thread {
        return None;
    }
    let item_id = match message {
        PromptMessage::Message(message) => derive::user_turn_item(&message.id),
        PromptMessage::Item(item) => item.id.clone(),
    };
    let reference = format!(
        "Read the message with t3_thread_read {{\"threadId\":{},\"itemId\":{},\"maxCharsPerItem\":20000}}",
        quoted(thread_id.as_str()),
        quoted(item_id.as_str()),
    );
    (js::utf16_len(&reference) < js::utf16_len(text)).then_some(reference)
}

fn has_context_records(
    context: Option<&Option<talia_contracts::OrchestrationMessageContext>>,
) -> bool {
    context
        .and_then(Option::as_ref)
        .is_some_and(|context| !context.records.is_empty())
}

/// The server's notice that a thread this one launched has finished
/// (`isLaunchCompletion`).
#[must_use]
pub fn is_launch_completion(message: &Message) -> bool {
    message.creation_source == CreationSource::Server
        && matches!(
            &message.notification,
            Some(Some(notification))
                if matches!(
                    &notification.source,
                    NotificationSource::System(source)
                        if matches!(source.launched_thread_id, Some(Some(_)))
                )
        )
}

/// `isLaunchNoticeItem`.
#[must_use]
pub fn is_launch_notice_item(item: &TurnItem) -> bool {
    matches!(
        item,
        TurnItem::Notification(item)
            if matches!(
                &item.source,
                NotificationSource::System(source)
                    if matches!(source.launched_thread_id, Some(Some(_)))
            )
    )
}

/// A steer or launch notice the agent has not read yet (`isUnreadSteer`).
#[must_use]
pub fn is_unread_steer(item: &TurnItem) -> bool {
    match item {
        TurnItem::Notification(notification) => {
            is_launch_notice_item(item)
                && notification.status == OrchestrationV2TurnItemStatus::Pending
        }
        TurnItem::UserMessage(message) => {
            message.status == OrchestrationV2TurnItemStatus::Pending
                && matches!(
                    message.input_intent,
                    InputIntent::Steer | InputIntent::PromotedQueuedToSteer
                )
        }
        _ => false,
    }
}

/// A wake a provider raised itself (`isBufferedProviderNotification`).
#[must_use]
pub fn is_buffered_provider_notification(message: &Message) -> bool {
    message.created_by == Actor::Agent
        && message.creation_source == CreationSource::Provider
        && matches!(message.notification, Some(Some(_)))
        && !matches!(message.delegated_completion, Some(Some(_)))
}

/// Acceptance and receipts cannot commit atomically; message ids are reused for
/// at-least-once delivery (`isUndeliveredMailboxSteer`). Needs `messages`,
/// `runs` and `provider_turns`.
#[must_use]
pub fn is_undelivered_mailbox_steer(records: &ThreadRecords, message_id: &MessageId) -> bool {
    let Some(message) = records
        .messages
        .iter()
        .find(|message| &message.id == message_id)
        .filter(|message| matches!(message.delegated_completion, Some(Some(_))))
    else {
        return false;
    };
    let Some(run) = records
        .runs
        .iter()
        .find(|run| Some(&run.id) == message.run_id.as_ref())
    else {
        return false;
    };
    run.user_message_id != message.id
        && (matches!(
            run.status,
            RunStatus::Completed
                | RunStatus::Failed
                | RunStatus::Interrupted
                | RunStatus::Cancelled
                | RunStatus::RolledBack
        ) || latest_provider_turn_for_attempt(
            &records.provider_turns,
            run.active_attempt_id.as_ref(),
        )
        .is_some_and(|turn| {
            turn.status == talia_contracts::OrchestrationV2ProviderTurnStatus::Completed
        }))
}
