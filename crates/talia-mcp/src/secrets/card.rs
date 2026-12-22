//! `secret_request.record`: the card in the timeline
//! (`Orchestrator.ts`, `dispatchSecretRequestRecord`). The command has no field
//! for a value, so no value can reach an event.

use async_trait::async_trait;
use talia_contracts::{
    OrchestrationV2SecretRequestStatus as SecretStatus,
    OrchestrationV2TurnItemSecretRequest as SecretCard,
    OrchestrationV2TurnItemStatus as ItemStatus,
};
use talia_kernel::{CommandHandler, Decide, DispatchError, RecordFilter, cause};
use talia_model::{Command, EventBody, EventDraft, InternalCommand, RecordField, TurnItem};
use talia_rules::provider_turn_for_run;

pub(crate) const COMMAND: &str = "secret_request.record";

pub(crate) struct Card;

#[async_trait]
impl CommandHandler for Card {
    async fn decide(&self, cx: &mut Decide<'_>, command: &Command) -> Result<(), DispatchError> {
        let record = match command {
            Command::Internal(internal) => internal.as_ref(),
            _ => return Err(cx.reject(command, "Not a secret request record.")),
        };
        let InternalCommand::SecretRequestRecord {
            thread_id,
            run_id,
            node_id,
            turn_item_id,
            label,
            reason,
            url,
            placeholder,
            delivery,
            fields,
            secret_status,
            ..
        } = record
        else {
            return Err(cx.reject(command, "Not a secret request record."));
        };

        let wanted = [
            RecordField::Runs,
            RecordField::Attempts,
            RecordField::ProviderTurns,
            RecordField::TurnItems,
        ];
        let filter = RecordFilter {
            turn_item_types: Some(vec!["secret_request"]),
            ..RecordFilter::default()
        };
        let records = cx.records(thread_id, &wanted, filter).await?;
        let failed = |why: String| cx.fail(command, cause(why));
        let Some(run) = records.runs.iter().find(|run| &run.id == run_id) else {
            return Err(failed(format!("Run {run_id} was not found.")));
        };
        let existing = records.turn_items.iter().find_map(|item| match item {
            TurnItem::SecretRequest(card) if &card.id == turn_item_id => Some(card.as_ref()),
            _ => None,
        });
        // Only a new card needs its run's current root. A steer restarts the
        // run under a new root, and the card asked before it must still close.
        if existing.is_none() && run.root_node_id.as_ref() != Some(node_id) {
            return Err(failed(format!(
                "Node {node_id} is not the root of run {run_id}."
            )));
        }
        if existing.is_some_and(|card| card.run_id.as_ref() != Some(run_id)) {
            return Err(failed(format!(
                "Secret request {turn_item_id} belongs to another run."
            )));
        }
        let node = existing.and_then(|card| card.node_id.clone());
        let node = node.unwrap_or_else(|| node_id.clone());
        let now = cx.now();
        let pending = *secret_status == SecretStatus::Pending;
        // A card that was answered stays as it was answered.
        let unchanged =
            existing.filter(|card| card.secret_status != SecretStatus::Pending || pending);
        let card = match unchanged {
            Some(card) => card.clone(),
            None => {
                let (provider_thread_id, provider_turn_id) = match existing {
                    Some(card) => (
                        card.provider_thread_id.clone(),
                        card.provider_turn_id.clone(),
                    ),
                    None => (
                        run.provider_thread_id.clone(),
                        provider_turn_for_run(&records, run).map(|turn| turn.id.clone()),
                    ),
                };
                let ordinal = match existing {
                    Some(card) => card.ordinal,
                    None => cx
                        .reads
                        .next_turn_item_ordinal(thread_id)
                        .await
                        .map_err(|error| DispatchError::Projection {
                            thread_id: thread_id.clone(),
                            cause: Some(cause(error)),
                        })?,
                };
                SecretCard {
                    deferred_work: None,
                    tool_non_execution_kind: None,
                    tool_surface: None,
                    tool_icon: None,
                    tool_source: None,
                    id: turn_item_id.clone(),
                    thread_id: thread_id.clone(),
                    run_id: Some(run_id.clone()),
                    node_id: Some(node.clone()),
                    provider_thread_id,
                    provider_turn_id,
                    native_item_ref: None,
                    parent_item_id: None,
                    ordinal,
                    status: match secret_status {
                        SecretStatus::Pending => ItemStatus::Waiting,
                        SecretStatus::Saved => ItemStatus::Completed,
                        SecretStatus::Declined | SecretStatus::Cancelled => ItemStatus::Cancelled,
                    },
                    title: Some(label.to_string()),
                    started_at: existing.and_then(|card| card.started_at).or(Some(now)),
                    completed_at: (!pending).then_some(now),
                    updated_at: now,
                    r#type: Default::default(),
                    label: label.clone(),
                    reason: reason.clone(),
                    url: url.clone().map(Some),
                    placeholder: placeholder.clone().map(Some),
                    delivery: delivery.map(Some),
                    fields: fields.clone().map(Some),
                    secret_status: *secret_status,
                }
            }
        };

        let thread = &records.thread;
        // An answer wakes a snoozed thread.
        if unchanged.is_none()
            && *secret_status == SecretStatus::Saved
            && matches!(thread.snoozed_until, Some(Some(_)))
        {
            let mut awake = thread.clone();
            awake.snoozed_until = Some(None);
            awake.snoozed_at = Some(None);
            awake.updated_at = now;
            let body = EventBody::ThreadUnsnoozed(Box::new(awake));
            let draft = EventDraft::new(thread_id.clone(), now, body);
            cx.emit(draft.instance(thread.provider_instance_id.clone()));
        }
        let body = EventBody::TurnItemUpdated(Box::new(TurnItem::SecretRequest(Box::new(card))));
        let draft = EventDraft::new(thread_id.clone(), now, body)
            .run(run_id.clone())
            .node(node)
            .instance(run.provider_instance_id.clone());
        cx.emit(draft);
        Ok(())
    }
}
