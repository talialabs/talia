//! The in-memory fold (`ProjectionStore.ts:1491-1696`).
//!
//! It differs from the SQL fold where upstream's two differ: it reads what it
//! keeps from the records it holds, not from the rows, and its `thread` follows
//! a provider thread without taking that thread's time.

use talia_kernel::Overlay;
use talia_model::{Event, EventBody, Plan, PlanId, Run, ThreadRecords};

use crate::turn_item::TurnItemFields;
use crate::{pull_request, rules};

/// `applyToProjection` over the pending events of one thread.
#[derive(Clone, Copy, Debug, Default)]
pub struct MemoryOverlay;

impl Overlay for MemoryOverlay {
    fn apply(&self, records: &mut ThreadRecords, events: &[Event]) {
        for event in events {
            if event.thread_id == records.thread.id {
                apply_to_records(records, event);
            }
        }
    }
}

/// Applies one event to the records, whichever thread the event names.
pub fn apply_to_records(records: &mut ThreadRecords, event: &Event) {
    use EventBody as E;
    if rules::moves_thread(event) {
        records.thread.updated_at = event.occurred_at;
    }
    match &event.body {
        E::ThreadCreated(thread)
        | E::ThreadArchived(thread)
        | E::ThreadUnarchived(thread)
        | E::ThreadDeleted(thread)
        | E::ThreadSettled(thread)
        | E::ThreadUnsettled(thread)
        | E::ThreadSnoozed(thread)
        | E::ThreadUnsnoozed(thread)
        | E::ThreadPinned(thread)
        | E::ThreadAutoSettleSet(thread)
        | E::ThreadUnpinned(thread)
        | E::ThreadPinReordered(thread)
        | E::ThreadActiveReordered(thread)
        | E::ThreadTagsUpdated(thread)
        | E::ThreadToolOverridesUpdated(thread)
        | E::ThreadVisited(thread)
        | E::ThreadMarkedUnread(thread)
        | E::ThreadMetadataUpdated(thread)
        | E::ThreadPullRequestSynced(thread)
        | E::ThreadIssueSynced(thread)
        | E::ThreadRuntimeModeUpdated(thread)
        | E::ThreadInteractionModeUpdated(thread)
        | E::ThreadModelSelectionUpdated(thread)
        | E::ThreadProviderSwitched(thread)
        | E::ThreadGuestShareUpdated(thread) => records.thread = (**thread).clone(),
        E::RunCreated(run) | E::RunUpdated(run) => {
            let mut next = (**run).clone();
            if let Some(current) = records.runs.iter().find(|current| current.id == next.id) {
                keep_recorded(&mut next, current);
            }
            upsert(&mut records.runs, next, |run| &run.id);
        }
        E::RunAttemptCreated(attempt) | E::RunAttemptUpdated(attempt) => {
            upsert(&mut records.attempts, (**attempt).clone(), |item| &item.id);
        }
        E::NodeUpdated(node) => upsert(&mut records.nodes, (**node).clone(), |item| &item.id),
        E::ProviderSessionAttached(session) | E::ProviderSessionUpdated(session) => {
            upsert(
                &mut records.provider_sessions,
                (**session).clone(),
                |item| &item.id,
            );
        }
        E::ProviderSessionDetached(detached) => records
            .provider_sessions
            .retain(|session| session.id != detached.provider_session_id),
        E::ProviderThreadUpdated(thread) => {
            if thread.app_thread_id.as_ref() == Some(&records.thread.id)
                && !rules::is_queued_placeholder(thread)
            {
                records.thread.active_provider_thread_id = Some(thread.id.clone());
            }
            let mut next = (**thread).clone();
            let previous = records
                .provider_threads
                .iter()
                .find(|previous| previous.id == next.id);
            rules::attribute_tasks(&mut next, previous, event);
            upsert(&mut records.provider_threads, next, |item| &item.id);
        }
        E::ProviderTurnUpdated(turn) => {
            let mut next = (**turn).clone();
            let previous = records
                .provider_turns
                .iter()
                .find(|previous| previous.id == next.id);
            rules::keep_usage(&mut next, previous);
            upsert(&mut records.provider_turns, next, |item| &item.id);
        }
        E::RuntimeRequestUpdated(request) => {
            upsert(&mut records.runtime_requests, (**request).clone(), |item| {
                &item.id
            });
        }
        E::MessageUpdated(message) => {
            upsert(&mut records.messages, (**message).clone(), |item| &item.id);
        }
        E::TurnItemUpdated(item) => {
            upsert(&mut records.turn_items, (**item).clone(), |item| {
                TurnItemFields::of(item).id
            });
        }
        E::CheckpointScopeCreated(scope) => {
            upsert(&mut records.checkpoint_scopes, (**scope).clone(), |item| {
                &item.id
            });
        }
        E::ThreadPullRequestLinkUpdated(link) => {
            pull_request::apply_link(&mut records.thread, link);
        }
        E::ThreadVisitRecorded(visit) => rules::visit(&mut records.thread, visit),
        E::RunBackgroundWorkCancelled(cancelled) => {
            if let Some(run) = records
                .runs
                .iter_mut()
                .find(|run| run.id == cancelled.run_id)
            {
                run.restart_cancelled_background_work =
                    Some(Some(cancelled.restart_cancelled_background_work.clone()));
            }
        }
        E::RunOutputSubmitted(submitted) => {
            if let Some(run) = records
                .runs
                .iter_mut()
                .find(|run| run.id == submitted.run_id)
            {
                run.output = Some(Some(submitted.output.clone()));
            }
        }
        E::SubagentUpdated(subagent) => {
            let mut next = (**subagent).clone();
            let current = records.subagents.iter().find(|task| task.id == next.id);
            if let Some(current) = current
                && !matches!(next.completion_delivery, Some(Some(_)))
                && matches!(current.completion_delivery, Some(Some(_)))
            {
                next.completion_delivery
                    .clone_from(&current.completion_delivery);
            }
            upsert(&mut records.subagents, next, |item| &item.id);
        }
        E::PlanUpdated(plan) => upsert(&mut records.plans, (**plan).clone(), plan_id),
        E::CheckpointCaptured(checkpoint) => {
            upsert(&mut records.checkpoints, (**checkpoint).clone(), |item| {
                &item.id
            });
        }
        E::CheckpointRollbackRequested(_) => {}
        E::ContextHandoffUpdated(handoff) => {
            upsert(&mut records.context_handoffs, (**handoff).clone(), |item| {
                &item.id
            });
        }
        E::ContextTransferCreated(transfer) | E::ContextTransferUpdated(transfer) => {
            upsert(
                &mut records.context_transfers,
                (**transfer).clone(),
                |item| &item.id,
            );
        }
    }
}

fn plan_id(plan: &Plan) -> &PlanId {
    match plan {
        Plan::ProposedPlan(plan) => &plan.id,
        Plan::TodoList(plan) => &plan.id,
    }
}

/// What a later lifecycle write leaves out stays; only a submission sets the
/// output (`preserveRunRecordedFields`).
fn keep_recorded(next: &mut Run, current: &Run) {
    fn keep<T: Clone>(next: &mut Option<Option<T>>, current: &Option<Option<T>>) {
        if !matches!(next, Some(Some(_))) && matches!(current, Some(Some(_))) {
            next.clone_from(current);
        }
    }
    keep(
        &mut next.delegated_completion,
        &current.delegated_completion,
    );
    keep(
        &mut next.restart_cancelled_background_work,
        &current.restart_cancelled_background_work,
    );
    keep(&mut next.explicit_queue, &current.explicit_queue);
    if matches!(current.output, Some(Some(_))) {
        next.output.clone_from(&current.output);
    }
}

/// `upsertById`: replaced in place, or added at the end.
fn upsert<T, I: PartialEq>(list: &mut Vec<T>, next: T, id: impl Fn(&T) -> &I) {
    match list.iter().position(|item| id(item) == id(&next)) {
        Some(at) => list[at] = next,
        None => list.push(next),
    }
}
