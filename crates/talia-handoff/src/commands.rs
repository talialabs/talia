//! The three commands of a move (`Orchestrator.ts`,
//! `dispatchThreadHandoffUpdate`, `dispatchHandoffRequestRecord`,
//! `dispatchThreadLinkOriginAdopt`).

use async_trait::async_trait;
use talia_contracts::{
    OrchestrationV2HandoffRequestStatus as CardStatus, OrchestrationV2ThreadHandoff as Handoff,
    OrchestrationV2TurnItemHandoffRequest as Card, OrchestrationV2TurnItemStatus as ItemStatus,
};
use talia_kernel::{CommandHandler, Decide, DispatchError, RecordFilter, cause};
use talia_model::{
    Command, EventBody, EventDraft, InternalCommand, RecordField, Run, RunStatus, ThreadRecords,
    TurnItem,
};
use talia_rules::{TurnItemFields as _, is_active_run, provider_turn_for_run};

pub(crate) const UPDATE: &str = "thread.handoff.update";
pub(crate) const RECORD: &str = "handoff_request.record";
pub(crate) const ADOPT: &str = "thread.link-origin.adopt";

fn internal<'a>(
    cx: &Decide<'_>,
    command: &'a Command,
) -> Result<&'a InternalCommand, DispatchError> {
    match command {
        Command::Internal(internal) => Ok(internal.as_ref()),
        _ => Err(cx.reject(command, "Not a command of a move.")),
    }
}

fn state(handoff: &Handoff) -> &'static str {
    match handoff {
        Handoff::Variant0(_) => "pending",
        Handoff::Variant1(_) => "departing",
        Handoff::Variant2(_) => "departed",
        Handoff::Variant3(_) => "failed",
    }
}

/// The environment, label and handoff id of a move that is starting.
fn starting(
    handoff: Option<&Handoff>,
) -> Option<(
    &talia_contracts::EnvironmentId,
    &str,
    &talia_contracts::TrimmedNonEmptyString,
)> {
    match handoff? {
        Handoff::Variant0(it) => Some((&it.environment_id, &it.label, &it.handoff_id)),
        Handoff::Variant1(it) => Some((&it.environment_id, &it.label, &it.handoff_id)),
        _ => None,
    }
}

/// The card with its run, as an event.
fn card_event(cx: &mut Decide<'_>, records: &ThreadRecords, run: &Run, card: Card) {
    let thread_id = records.thread.id.clone();
    let node = card.node_id.clone();
    let body = EventBody::TurnItemUpdated(Box::new(TurnItem::HandoffRequest(Box::new(card))));
    let mut draft = EventDraft::new(thread_id, cx.now(), body)
        .run(run.id.clone())
        .instance(run.provider_instance_id.clone());
    if let Some(node) = node {
        draft = draft.node(node);
    }
    cx.emit(draft);
}

fn cards(records: &ThreadRecords) -> impl Iterator<Item = &Card> {
    records.turn_items.iter().filter_map(|item| match item {
        TurnItem::HandoffRequest(card) => Some(card.as_ref()),
        _ => None,
    })
}

async fn records(
    cx: &Decide<'_>,
    thread_id: &talia_model::ThreadId,
    fields: &[RecordField],
) -> Result<ThreadRecords, DispatchError> {
    let filter = RecordFilter {
        turn_item_types: Some(vec!["handoff_request"]),
        ..RecordFilter::default()
    };
    cx.records(thread_id, fields, filter).await
}

/// `thread.handoff.update`: moves a thread through a move, from the state the
/// sender saw.
pub(crate) struct Update;

#[async_trait]
impl CommandHandler for Update {
    async fn decide(&self, cx: &mut Decide<'_>, command: &Command) -> Result<(), DispatchError> {
        let InternalCommand::ThreadHandoffUpdate {
            thread_id,
            expected,
            handoff,
            accept_request_id,
            ..
        } = internal(cx, command)?
        else {
            return Err(cx.reject(command, "Not a move update."));
        };
        let wanted = [RecordField::Runs, RecordField::TurnItems];
        let records = records(cx, thread_id, &wanted).await?;
        let failed = |why: String| cx.fail(command, cause(why));
        let thread = &records.thread;
        if thread.deleted_at.is_some() {
            return Err(failed(format!("Thread {} is deleted.", thread.id)));
        }
        let current = thread.handoff.as_ref().and_then(Option::as_ref).map(state);
        if current != expected.as_deref() {
            let why = match current {
                None => "This thread is not being moved.".to_owned(),
                Some(current) => format!(
                    "This thread's move is {current}, not {}.",
                    expected.as_deref().unwrap_or("absent")
                ),
            };
            return Err(failed(why));
        }
        let next = handoff.as_deref();
        let departs = matches!(next, Some(Handoff::Variant1(_)));
        let waits_or_runs =
            |run: &Run| is_active_run(run) || matches!(run.status, RunStatus::Queued);
        if departs && records.runs.iter().any(waits_or_runs) {
            return Err(failed(
                "A thread moves only while no turn runs or waits on it.".to_owned(),
            ));
        }
        let now = cx.now();
        if let Some(item_id) = accept_request_id {
            let Some((environment, label, handoff_id)) = starting(next) else {
                return Err(failed(
                    "A move request can only be accepted when starting a move.".to_owned(),
                ));
            };
            let request = cards(&records).find(|card| &card.id == item_id);
            let Some(request) = request.filter(|card| card.handoff_status == CardStatus::Pending)
            else {
                return Err(failed(
                    "This request to move the thread was already answered.".to_owned(),
                ));
            };
            let run = records
                .runs
                .iter()
                .find(|run| Some(&run.id) == request.run_id.as_ref());
            let Some(run) = run else {
                return Err(failed(
                    "The move request's run no longer exists.".to_owned(),
                ));
            };
            let mut card = request.clone();
            card.handoff_status = CardStatus::Accepted;
            card.status = ItemStatus::Completed;
            card.completed_at = Some(now);
            card.updated_at = now;
            card.accepted_environment_id = Some(Some(environment.clone()));
            card.accepted_label = Some(Some(label.to_owned()));
            card.accepted_handoff_id = Some(Some(handoff_id.clone()));
            card_event(cx, &records, run, card);
        }
        // The agent that asked reads its card, not the thread's move.
        if let Some(Handoff::Variant3(failure)) = next {
            for request in cards(&records) {
                let accepted = request.handoff_status == CardStatus::Accepted
                    && request
                        .accepted_handoff_id
                        .as_ref()
                        .and_then(Option::as_ref)
                        == Some(&failure.handoff_id);
                if !accepted || request.failure.as_ref().is_some_and(Option::is_some) {
                    continue;
                }
                let run = records
                    .runs
                    .iter()
                    .find(|run| Some(&run.id) == request.run_id.as_ref());
                let Some(run) = run else { continue };
                let mut card = request.clone();
                card.failure = Some(Some(failure.last_error.clone()));
                card.updated_at = now;
                card_event(cx, &records, run, card);
            }
        }
        let mut moved = records.thread.clone();
        moved.handoff = handoff.as_deref().map(|handoff| Some(handoff.clone()));
        moved.updated_at = now;
        let instance = moved.provider_instance_id.clone();
        let body = EventBody::ThreadMetadataUpdated(Box::new(moved));
        cx.emit(EventDraft::new(thread_id.clone(), now, body).instance(instance));
        Ok(())
    }
}

/// `handoff_request.record`: the card in the timeline.
pub(crate) struct Record;

#[async_trait]
impl CommandHandler for Record {
    async fn decide(&self, cx: &mut Decide<'_>, command: &Command) -> Result<(), DispatchError> {
        let InternalCommand::HandoffRequestRecord {
            thread_id,
            run_id,
            node_id,
            turn_item_id,
            environment_id,
            label,
            project_id,
            continuation_prompt,
            handoff_status,
            ..
        } = internal(cx, command)?
        else {
            return Err(cx.reject(command, "Not a move request record."));
        };
        let wanted = [
            RecordField::Runs,
            RecordField::Nodes,
            RecordField::TurnItems,
            RecordField::Attempts,
            RecordField::ProviderTurns,
        ];
        let records = records(cx, thread_id, &wanted).await?;
        let failed = |why: String| cx.fail(command, cause(why));
        let run = records.runs.iter().find(|run| &run.id == run_id);
        let existing = records
            .turn_items
            .iter()
            .find(|item| item.id() == turn_item_id);
        let existing = match existing {
            None => None,
            Some(TurnItem::HandoffRequest(card)) if card.run_id.as_ref() == Some(run_id) => {
                Some(card.as_ref())
            }
            Some(_) => {
                return Err(failed(format!(
                    "Turn item {turn_item_id} is not a move request of run {run_id}."
                )));
            }
        };
        let pending = *handoff_status == CardStatus::Pending;
        // An answered card stays answered, so a late close cannot reopen or relabel it.
        if existing.is_some_and(|card| card.handoff_status != CardStatus::Pending) {
            if *handoff_status == CardStatus::Declined {
                return Err(failed(
                    "This request to move the thread was already answered.".to_owned(),
                ));
            }
            return Ok(());
        }
        if existing.is_some() && pending {
            return Ok(());
        }
        let Some(run) = run else {
            return Err(failed(format!("Run {run_id} does not exist.")));
        };
        // Only a new card must sit on the run's current root: a steering restart can replace it.
        if existing.is_none() && run.root_node_id.as_ref() != Some(node_id) {
            return Err(failed(format!(
                "Node {node_id} is not the root of run {run_id}."
            )));
        }
        let node = match existing {
            Some(card) => card.node_id.clone(),
            None => Some(node_id.clone()),
        };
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
        let (provider_thread_id, provider_turn_id) = match existing {
            Some(card) => (
                card.provider_thread_id
                    .clone()
                    .or_else(|| run.provider_thread_id.clone()),
                card.provider_turn_id.clone(),
            ),
            None => (
                run.provider_thread_id.clone(),
                provider_turn_for_run(&records, run).map(|turn| turn.id.clone()),
            ),
        };
        let card = Card {
            deferred_work: None,
            tool_non_execution_kind: None,
            tool_surface: None,
            tool_icon: None,
            tool_source: None,
            id: turn_item_id.clone(),
            thread_id: thread_id.clone(),
            run_id: Some(run_id.clone()),
            node_id: node,
            provider_thread_id,
            provider_turn_id,
            native_item_ref: None,
            parent_item_id: None,
            ordinal,
            status: match handoff_status {
                CardStatus::Pending => ItemStatus::Waiting,
                CardStatus::Accepted => ItemStatus::Completed,
                CardStatus::Declined | CardStatus::Cancelled => ItemStatus::Cancelled,
            },
            title: Some("Move this thread".to_owned()),
            started_at: existing.and_then(|card| card.started_at).or(Some(now)),
            completed_at: (!pending).then_some(now),
            updated_at: now,
            r#type: Default::default(),
            environment_id: environment_id.clone().map(Some),
            label: label.clone().map(Some),
            project_id: project_id.clone().map(Some),
            continuation_prompt: continuation_prompt.clone().map(Some),
            handoff_status: *handoff_status,
            accepted_environment_id: None,
            accepted_label: None,
            accepted_handoff_id: None,
            failure: None,
        };
        card_event(cx, &records, run, card);
        Ok(())
    }
}

/// `thread.link-origin.adopt`: makes a thread a link moved here an ordinary one.
pub(crate) struct Adopt;

#[async_trait]
impl CommandHandler for Adopt {
    async fn decide(&self, cx: &mut Decide<'_>, command: &Command) -> Result<(), DispatchError> {
        let InternalCommand::ThreadLinkOriginAdopt { thread_id, .. } = internal(cx, command)?
        else {
            return Err(cx.reject(command, "Not an adoption."));
        };
        let records = cx.records(thread_id, &[], RecordFilter::default()).await?;
        let mut thread = records.thread;
        if thread.deleted_at.is_some() {
            return Err(cx.fail(command, cause(format!("Thread {} is deleted.", thread.id))));
        }
        let Some(Some(origin)) = &mut thread.link_origin else {
            return Ok(());
        };
        if matches!(origin.adopted, Some(Some(_))) {
            return Ok(());
        }
        origin.adopted = Some(Some(Default::default()));
        let now = cx.now();
        thread.updated_at = now;
        let instance = thread.provider_instance_id.clone();
        let body = EventBody::ThreadMetadataUpdated(Box::new(thread));
        cx.emit(EventDraft::new(thread_id.clone(), now, body).instance(instance));
        Ok(())
    }
}
