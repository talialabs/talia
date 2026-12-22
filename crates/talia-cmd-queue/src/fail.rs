//! A queued run that could not start fails, so that the thread shows why
//! (`failQueuedRunStart`, `Orchestrator.ts:2685-2811`).

use std::error::Error;

use talia_contracts::{
    OrchestrationV2ExecutionNodeStatus as NodeStatus,
    OrchestrationV2ProviderFailureClass as FailureClass,
    OrchestrationV2RunAttemptStatus as AttemptStatus, OrchestrationV2TurnItemError as ErrorItem,
    OrchestrationV2TurnItemStatus as ItemStatus, TrimmedNonEmptyString,
};
use talia_kernel::{Cause, DispatchError, RecordFilter};
use talia_model::*;
use talia_provider::{KnownFailure, find_cause};
use talia_rules as rules;

use crate::Queue;

/// The text of an error that was written for the user (`curatedCauseMessages`).
/// Any other text may hold an agent's output, so it only goes to the log.
fn known_message(error: &DispatchError) -> Option<String> {
    let mut next: Option<&(dyn Error + 'static)> = Some(error);
    for _ in 0..16 {
        let error = next?;
        if let Some(shared) = error.downcast_ref::<Cause>() {
            next = Some(&**shared);
            continue;
        }
        if let Some(known) = error.downcast_ref::<KnownFailure>() {
            return Some(known.0.clone());
        }
        next = error.source();
    }
    None
}

fn text(text: &str) -> TrimmedNonEmptyString {
    let text = TrimmedNonEmptyString::new(text);
    text.expect("the text is not blank")
}

/// `makeProviderFailure` as the queue calls it.
fn failure(error: &DispatchError) -> ProviderFailure {
    let message = known_message(error).and_then(|known| TrimmedNonEmptyString::new(known).ok());
    let (class, code) = match find_cause::<rules::CapabilityUnsupported>(error) {
        Some(_) => (FailureClass::ValidationError, "context_handoff_unsupported"),
        None => (FailureClass::Unknown, "queued_start_failed"),
    };
    ProviderFailure {
        class,
        message: message.unwrap_or_else(|| text("Provider turn failed.")),
        code: Some(text(code)),
        retryable: None,
        reset_at: None,
        verification_url: None,
    }
}

impl Queue {
    /// `chosen` is the run that was asked for; otherwise the next one failed.
    pub(crate) async fn fail_start(
        &self,
        thread_id: &ThreadId,
        error: &DispatchError,
        chosen: Option<&RunId>,
    ) -> Result<(), DispatchError> {
        const FIELDS: &[RecordField] = &[
            RecordField::Runs,
            RecordField::Nodes,
            RecordField::Attempts,
            RecordField::ProviderThreads,
            RecordField::TurnItems,
            RecordField::Messages,
        ];
        let filter = RecordFilter {
            turn_item_types: Some(vec!["user_message"]),
            message_roles: Some(vec!["user"]),
            ..Default::default()
        };
        let records = self.read(thread_id, FIELDS, filter).await?;
        let run = match chosen {
            None => rules::next_queued_run(&records),
            Some(chosen) => { records.runs.iter() }
                .find(|run| run.id == *chosen && run.status == RunStatus::Queued),
        };
        let Some(run) = run else { return Ok(()) };
        let now = self.now();
        let node =
            { records.nodes.iter() }.find(|node| Some(&node.id) == run.root_node_id.as_ref());
        let draft = |body| {
            let mut draft = EventDraft::new(thread_id.clone(), now, body)
                .run(run.id.clone())
                .instance(run.provider_instance_id.clone());
            draft.node_id = node.map(|node| node.id.clone());
            draft
        };
        let mut events = Vec::new();
        // A message that went back to the queue kept its item, hidden while it
        // waits. Show it beside the error.
        for item in &records.turn_items {
            let TurnItem::UserMessage(item) = item else {
                continue;
            };
            if item.run_id.as_ref() != Some(&run.id) {
                continue;
            }
            let mut item = item.as_ref().clone();
            item.status = ItemStatus::Failed;
            item.completed_at = Some(now);
            item.updated_at = now;
            let message = records.messages.iter().find(|m| m.id == item.message_id);
            let item = match message {
                Some(message) => rules::notification_turn_item(item, message, &[]),
                None => TurnItem::UserMessage(Box::new(item)),
            };
            events.push(draft(EventBody::TurnItemUpdated(Box::new(item))));
        }
        let attempt = { records.attempts.iter() }
            .find(|attempt| Some(&attempt.id) == run.active_attempt_id.as_ref());
        if let Some(node) = node {
            if let Some(attempt) = attempt {
                let mut attempt = attempt.clone();
                attempt.status = AttemptStatus::Failed;
                attempt.completed_at = Some(now);
                events.push(draft(EventBody::RunAttemptUpdated(Box::new(attempt))));
            }
            let mut node = node.clone();
            node.status = NodeStatus::Failed;
            node.completed_at = Some(now);
            events.push(draft(EventBody::NodeUpdated(Box::new(node))));
        }
        let thread = { records.provider_threads.iter() }
            .find(|thread| Some(&thread.id) == run.provider_thread_id.as_ref());
        if let (Some(node), Some(thread)) = (node, thread) {
            let native = format!("queued-start-failure:{}", run.id);
            let item = TurnItem::Error(Box::new(ErrorItem {
                deferred_work: None,
                tool_non_execution_kind: None,
                tool_surface: None,
                tool_icon: None,
                tool_source: None,
                id: derive::turn_item_from_provider_item(&thread.driver, &native),
                thread_id: thread_id.clone(),
                run_id: Some(run.id.clone()),
                node_id: Some(node.id.clone()),
                provider_thread_id: Some(thread.id.clone()),
                provider_turn_id: None,
                native_item_ref: None,
                parent_item_id: None,
                ordinal: self.next_item_ordinal(thread_id).await?,
                status: ItemStatus::Failed,
                title: Some("Queued provider could not start".to_owned()),
                started_at: Some(now),
                completed_at: Some(now),
                updated_at: now,
                r#type: Default::default(),
                failure: failure(error),
                retry: None,
            }));
            events.push(draft(EventBody::TurnItemUpdated(Box::new(item))));
        }
        let mut failed = run.clone();
        failed.status = RunStatus::Failed;
        failed.queue_position = Some(None);
        failed.completed_at = Some(now);
        events.push(draft(EventBody::RunUpdated(Box::new(failed))));
        self.write(thread_id, events, Vec::new()).await
    }
}
