//! `feedback_request.record`: the card in the timeline (`Orchestrator.ts`,
//! `dispatchFeedbackRequestRecord`).

use async_trait::async_trait;
use talia_contracts::{
    AgentFeedbackRequestStatus as Status, OrchestrationV2TurnItemFeedbackRequest as Card,
    OrchestrationV2TurnItemStatus as ItemStatus,
};
use talia_kernel::{CommandHandler, Decide, DispatchError, RecordFilter, cause};
use talia_model::{Command, EventBody, EventDraft, InternalCommand, RecordField, TurnItem};
use talia_rules::{TurnItemFields as _, provider_turn_for_run};

pub(crate) const COMMAND: &str = "feedback_request.record";

pub(crate) struct Record;

#[async_trait]
impl CommandHandler for Record {
    async fn decide(&self, cx: &mut Decide<'_>, command: &Command) -> Result<(), DispatchError> {
        let record = match command {
            Command::Internal(internal) => internal.as_ref(),
            _ => return Err(cx.reject(command, "Not a feedback request record.")),
        };
        let InternalCommand::FeedbackRequestRecord {
            thread_id,
            run_id,
            node_id,
            turn_item_id,
            preview,
            conversation_trace,
            feedback_status,
            ..
        } = record
        else {
            return Err(cx.reject(command, "Not a feedback request record."));
        };
        let wanted = [
            RecordField::Runs,
            RecordField::Attempts,
            RecordField::ProviderTurns,
            RecordField::TurnItems,
        ];
        let filter = RecordFilter {
            turn_item_types: Some(vec!["feedback_request"]),
            ..RecordFilter::default()
        };
        let records = cx.records(thread_id, &wanted, filter).await?;
        let failed = |why: String| cx.fail(command, cause(why));
        let mut items = records.turn_items.iter();
        let existing = match items.find(|item| item.id() == turn_item_id) {
            None => None,
            Some(TurnItem::FeedbackRequest(card)) if card.run_id.as_ref() == Some(run_id) => {
                Some(card.as_ref())
            }
            Some(_) => {
                return Err(failed(format!(
                    "Turn item {turn_item_id} is not a feedback report of run {run_id}."
                )));
            }
        };
        let pending = *feedback_status == Status::Pending;
        // A decided card stays decided, so a late close cannot reopen or relabel it.
        if existing.is_some_and(|card| card.feedback_status != Status::Pending || pending) {
            return Ok(());
        }
        let Some(run) = records.runs.iter().find(|run| &run.id == run_id) else {
            return Err(failed(format!("Run {run_id} does not exist.")));
        };
        // Only a new card must sit on the run's current root: a steering
        // restart can replace the root before the user answers.
        if existing.is_none() && run.root_node_id.as_ref() != Some(node_id) {
            return Err(failed(format!(
                "Node {node_id} is not the root of run {run_id}."
            )));
        }
        let now = cx.now();
        let ordinal = match existing {
            Some(card) => card.ordinal,
            None => {
                let next = cx.reads.next_turn_item_ordinal(thread_id).await;
                next.map_err(|error| DispatchError::Projection {
                    thread_id: thread_id.clone(),
                    cause: Some(cause(error)),
                })?
            }
        };
        let node = existing.and_then(|card| card.node_id.clone());
        let node = node.unwrap_or_else(|| node_id.clone());
        let card = Card {
            deferred_work: None,
            tool_non_execution_kind: None,
            tool_surface: None,
            tool_icon: None,
            tool_source: None,
            id: turn_item_id.clone(),
            thread_id: thread_id.clone(),
            run_id: Some(run_id.clone()),
            node_id: Some(node.clone()),
            provider_thread_id: { existing.and_then(|card| card.provider_thread_id.clone()) }
                .or_else(|| run.provider_thread_id.clone()),
            provider_turn_id: match existing {
                Some(card) => card.provider_turn_id.clone(),
                None => provider_turn_for_run(&records, run).map(|turn| turn.id.clone()),
            },
            native_item_ref: None,
            parent_item_id: None,
            ordinal,
            status: match feedback_status {
                Status::Pending => ItemStatus::Waiting,
                Status::Sent => ItemStatus::Completed,
                Status::Declined | Status::Cancelled => ItemStatus::Cancelled,
            },
            title: Some("Feedback for the T3 team".to_owned()),
            started_at: existing.and_then(|card| card.started_at).or(Some(now)),
            completed_at: (!pending).then_some(now),
            updated_at: now,
            r#type: Default::default(),
            preview: preview.clone(),
            // An answered card keeps only what was sent: its answer drops the
            // text that was not.
            conversation_trace: conversation_trace.clone(),
            feedback_status: *feedback_status,
        };
        let body = EventBody::TurnItemUpdated(Box::new(TurnItem::FeedbackRequest(Box::new(card))));
        let draft = EventDraft::new(thread_id.clone(), now, body)
            .run(run_id.clone())
            .node(node)
            .instance(run.provider_instance_id.clone());
        cx.emit(draft);
        Ok(())
    }
}
