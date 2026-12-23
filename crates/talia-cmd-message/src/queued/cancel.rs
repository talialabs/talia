//! A queued message is deleted (`dispatchQueuedRunCancel`,
//! `Orchestrator.ts:14492-14555`).

use talia_contracts::{
    OrchestrationV2CommandQueuedRunCancel as Cancel,
    OrchestrationV2ConversationMessageDelegatedCompletion as Wake,
    OrchestrationV2DelegatedCompletionCohort as Cohort,
    OrchestrationV2DelegatedCompletionCohortDisposition as Disposition,
    OrchestrationV2DelegatedCompletionTaskDelivery as TaskDelivery,
    OrchestrationV2DelegatedCompletionTaskDeliveryState as DeliveryState,
    OrchestrationV2SubagentOrigin as Origin, PositiveInt, ThreadGuestMessageStatus as GuestStatus,
};
use talia_kernel::{Decide, DispatchError, RecordFilter};
use talia_model::*;
use talia_rules as rules;

use super::{message_of, queued};
use crate::Services;
use crate::refuse::value;

pub(super) async fn run(
    services: &Services,
    cx: &mut Decide<'_>,
    command: &Command,
    cancel: &Cancel,
) -> Result<(), DispatchError> {
    const FIELDS: &[RecordField] = &[
        RecordField::Runs,
        RecordField::Messages,
        RecordField::Nodes,
        RecordField::Attempts,
        RecordField::Subagents,
        RecordField::TurnItems,
    ];
    let filter = RecordFilter {
        turn_item_types: Some(Vec::new()),
        message_roles: Some(vec!["user"]),
        message_run_ids: Some(vec![cancel.run_id.clone()]),
        omit_settled_leaf_nodes: true,
        ..Default::default()
    };
    let records = cx.records(&cancel.thread_id, FIELDS, filter).await?;
    let run = queued(cx, command, &records, &cancel.run_id, "Run")?;
    let message = message_of(&records, run);
    let now = cx.now();
    if let Some(wake) = message.and_then(|message| value(&message.delegated_completion)) {
        dispose_results(services, cx, &records, wake, now).await?;
    }
    for event in rules::queued_run_cancellation_events(&records, run, now) {
        cx.emit(event);
    }
    if let Some(message) = message {
        dismiss_guest_message(cx, &records.thread, message, now);
    }
    Ok(())
}

/// The results a deleted wake carried are not delivered any more
/// (`disposeDelegatedCompletionCohort`). While other tasks of the same run have
/// not reported, the cohort stays open and the delivery stays this wake's, so
/// that its end makes the next one. An answer that a carried task shares moves
/// on to that task.
async fn dispose_results(
    services: &Services,
    cx: &mut Decide<'_>,
    records: &ThreadRecords,
    wake: &Wake,
    now: Timestamp,
) -> Result<(), DispatchError> {
    let Some(parent) = { records.runs.iter() }.find(|run| run.id == wake.parent_run_id) else {
        return Ok(());
    };
    let cohort = value(&parent.delegated_completion);
    let tasks: Vec<&Subagent> = { records.subagents.iter() }
        .filter(|task| task.origin == Origin::AppOwned && task.run_id.as_ref() == Some(&parent.id))
        .collect();
    if cohort.is_none() && tasks.is_empty() {
        return Ok(());
    }
    let state = |task: &Subagent| value(&task.completion_delivery).map(|delivery| delivery.state);
    // Settling the thread ends the whole cohort.
    let is_open = !cx.dispose_whole_cohort
        && cohort.is_some_and(|cohort| cohort.disposition == Disposition::Open);
    let handed_on = match services.delegation.get().filter(|_| is_open) {
        Some(delegation) => {
            let tasks: Vec<Subagent> = tasks.iter().map(|task| (*task).clone()).collect();
            delegation
                .wake_deleted(cx, &parent.id, &tasks, &wake.task_ids)
                .await?
        }
        None => Vec::new(),
    };
    let stays = |task: &Subagent| {
        handed_on.contains(&task.id)
            || is_open
                && !wake.task_ids.contains(&task.id)
                && matches!(
                    state(task),
                    None | Some(DeliveryState::Pending | DeliveryState::Claimed)
                )
    };
    let staying: Vec<bool> = tasks.iter().map(|task| stays(task)).collect();
    let mut updated = parent.clone();
    if handed_on.is_empty() && !staying.contains(&true) {
        updated.delegated_completion = Some(Some(Cohort {
            disposition: Disposition::Disposed,
            reopened_after_stop: None,
            next_generation: cohort
                .map_or_else(|| PositiveInt::from(1_u8), |cohort| cohort.next_generation),
            delivery: None,
        }));
    }
    cx.emit(crate::queue::run_updated(updated, now));
    for (task, stays) in tasks.into_iter().zip(staying) {
        let is_closed = matches!(
            state(task),
            Some(DeliveryState::Acknowledged | DeliveryState::Delivered | DeliveryState::Disposed)
        );
        if stays || is_closed {
            continue;
        }
        let mut updated = task.clone();
        updated.completion_delivery = Some(Some(TaskDelivery {
            state: DeliveryState::Disposed,
            observed_by_run_id: None,
            shared_remote_result: None,
        }));
        updated.updated_at = now;
        let body = EventBody::SubagentUpdated(Box::new(updated));
        let mut event = EventDraft::new(parent.thread_id.clone(), now, body)
            .node(task.id.clone())
            .instance(task.provider_instance_id.clone());
        event.run_id = task.run_id.clone();
        event.driver = Some(task.driver.clone());
        cx.emit(event);
    }
    Ok(())
}

/// A guest sees that the message will not be sent
/// (`guestShareAfterCancelledSend`).
fn dismiss_guest_message(cx: &mut Decide<'_>, thread: &Thread, message: &Message, now: Timestamp) {
    let guest = value(&message.context).and_then(|context| value(&context.guest));
    let (Some(guest), Some(share)) = (guest, value(&thread.guest_share)) else {
        return;
    };
    if value(&guest.share_id) != Some(&share.id) {
        return;
    }
    let sent = { share.messages.iter() }.position(|it| it.id == guest.guest_message_id);
    let Some(at) = sent.filter(|at| share.messages[*at].status == GuestStatus::Sent) else {
        return;
    };
    let mut share = share.clone();
    share.messages[at].status = GuestStatus::Dismissed;
    let mut thread = thread.clone();
    thread.guest_share = Some(Some(share));
    thread.updated_at = now;
    let instance = thread.provider_instance_id.clone();
    let id = thread.id.clone();
    let body = EventBody::ThreadGuestShareUpdated(Box::new(thread));
    cx.emit(EventDraft::new(id, now, body).instance(instance));
}
