//! Which part of a thread's history a provider still sees: fresh starts,
//! compaction, forks and handoffs (`contextBoundary.ts`, `Orchestrator.ts`).

use std::collections::{HashMap, HashSet};

use talia_contracts::{
    OrchestrationV2ContextSourcePoint as SourcePoint,
    OrchestrationV2ContextTransferStatus as TransferStatus,
    OrchestrationV2ContextTransferType as TransferType,
    OrchestrationV2ThreadHistoryOrigin as HistoryOrigin,
    OrchestrationV2TurnItemStatus as TurnItemStatus,
    OrchestrationV2TurnItemUserMessage as UserMessageItem,
    OrchestrationV2UserMessageInputIntent as InputIntent,
};
use talia_model::{
    ContextHandoffId, ContextTransfer, EventBody, EventDraft, Message, ProviderInstanceId,
    ProviderThread, ProviderThreadId, Run, RunId, RunStatus, ThreadRecords, Timestamp, TurnItem,
};

use crate::runs::{cancelled_before_start, is_handoff_source_run};
use crate::sessions::{is_delivered_provider_turn, provider_thread_for_run, provider_turn_for_run};
use crate::turn_items::TurnItemFields;

/// The schedule that sent the run's prompt, when one did
/// (`scheduledRunTaskId`).
#[must_use]
pub fn scheduled_run_task_id<'a>(run: &Run, turn_items: &'a [TurnItem]) -> Option<&'a str> {
    // A steering restart replaces the run's message; its first prompt still
    // records its origin.
    let prompts = || {
        turn_items.iter().filter_map(|item| match item {
            // A notification can start the run, leaving a steer as its first
            // user message.
            TurnItem::UserMessage(item)
                if matches!(
                    item.input_intent,
                    InputIntent::TurnStart | InputIntent::QueuedTurn
                ) =>
            {
                Some(&**item)
            }
            _ => None,
        })
    };
    let prompt: Option<&UserMessageItem> = prompts()
        .filter(|item| item.run_id.as_ref() == Some(&run.id))
        .min_by_key(|item| item.ordinal)
        .or_else(|| prompts().find(|item| item.message_id == run.user_message_id));
    prompt?
        .scheduled_task_id
        .as_ref()?
        .as_ref()
        .map(|id| id.as_str())
}

/// A fresh-session schedule run starts a side conversation; the thread's own
/// one continues past it (`isScheduledFreshRun`).
#[must_use]
pub fn is_scheduled_fresh_run(run: &Run, turn_items: &[TurnItem]) -> bool {
    run.fresh_context == Some(Some(true)) && scheduled_run_task_id(run, turn_items).is_some()
}

/// Ordinal of the latest started, not rolled back, fresh-context run. Runs
/// before it never reach a provider again (`contextBoundaryOrdinal`). Needs
/// `runs` and `turn_items`.
#[must_use]
pub fn context_boundary_ordinal(records: &ThreadRecords) -> u64 {
    records
        .runs
        .iter()
        .filter(|run| {
            run.fresh_context == Some(Some(true))
                && !matches!(run.status, RunStatus::Queued | RunStatus::RolledBack)
                && !cancelled_before_start(run)
                && !is_scheduled_fresh_run(run, &records.turn_items)
        })
        .map(|run| run.ordinal)
        .max()
        .unwrap_or(0)
}

/// The boundary, and the rows of runs from it on; all rows when nothing was
/// cleared (`turnItemsSinceContextBoundary`).
#[must_use]
pub fn turn_items_since_context_boundary(records: &ThreadRecords) -> (u64, Vec<&TurnItem>) {
    let boundary = context_boundary_ordinal(records);
    if boundary == 0 {
        return (boundary, records.turn_items.iter().collect());
    }
    let kept: HashSet<&RunId> = records
        .runs
        .iter()
        .filter(|run| run.ordinal >= boundary)
        .map(|run| &run.id)
        .collect();
    let items = records
        .turn_items
        .iter()
        .filter(|item| item.run_id().is_some_and(|run| kept.contains(run)))
        .collect();
    (boundary, items)
}

/// Root provider threads another one has compacted past: resuming one would
/// bring back the history that compaction dropped
/// (`providerThreadsRetiredByCompaction`). Needs `provider_threads`, `runs` and
/// `turn_items`; returns them in the order of `provider_threads`.
#[must_use]
pub fn provider_threads_retired_by_compaction<'a>(
    records: &'a ThreadRecords,
    completed_compactions: &[TurnItem],
) -> Vec<&'a ProviderThreadId> {
    let roots: Vec<&ProviderThread> = records
        .provider_threads
        .iter()
        .filter(|thread| {
            thread.app_thread_id.as_ref() == Some(&records.thread.id)
                && thread.owner_node_id.is_none()
        })
        .collect();
    // A fresh-session schedule run compacts its own side conversation, not the
    // thread's.
    let ordinal_of: HashMap<&RunId, u64> = records
        .runs
        .iter()
        .filter(|run| {
            run.status != RunStatus::RolledBack && !is_scheduled_fresh_run(run, &records.turn_items)
        })
        .map(|run| (&run.id, run.ordinal))
        .collect();
    let mut compacted_at: HashMap<&ProviderThreadId, u64> = HashMap::new();
    for item in completed_compactions {
        let TurnItem::Compaction(item) = item else {
            continue;
        };
        if item.status != TurnItemStatus::Completed {
            continue;
        }
        let Some(root) = roots
            .iter()
            .find(|root| Some(&root.id) == item.provider_thread_id.as_ref())
        else {
            continue;
        };
        let Some(&ordinal) = item.run_id.as_ref().and_then(|run| ordinal_of.get(run)) else {
            continue;
        };
        let at = compacted_at.entry(&root.id).or_insert(0);
        *at = (*at).max(ordinal);
    }
    roots
        .iter()
        .filter(|thread| {
            // Imported, forked and turn-0-rewound roots hold native history;
            // pending reservations do not.
            let last = thread
                .last_run_ordinal
                .or_else(|| thread.native_thread_ref.as_ref().map(|_| 0));
            last.is_some_and(|last| {
                compacted_at
                    .iter()
                    .any(|(id, &ordinal)| **id != thread.id && ordinal > last)
            })
        })
        .map(|thread| &thread.id)
        .collect()
}

/// Threads with no started run (imported, or reserved by another queued run)
/// never cross the boundary (`providerThreadPredatesBoundary`).
#[must_use]
pub fn provider_thread_predates_boundary(provider_thread: &ProviderThread, boundary: u64) -> bool {
    boundary > 0
        && provider_thread
            .first_run_ordinal
            .is_none_or(|first| first < boundary)
}

fn active_provider_thread(records: &ThreadRecords) -> Option<&ProviderThread> {
    records
        .provider_threads
        .iter()
        .find(|thread| Some(&thread.id) == records.thread.active_provider_thread_id.as_ref())
}

/// The provider thread a message continues: the active one, unless a
/// fresh-session schedule run started it or it predates the latest fresh start
/// (`conversationProviderThread`). Needs `provider_threads`, `runs` and
/// `turn_items`.
#[must_use]
pub fn conversation_provider_thread(records: &ThreadRecords) -> Option<&ProviderThread> {
    let items = &records.turn_items;
    let fresh_schedules: HashSet<Option<&str>> = records
        .runs
        .iter()
        .filter(|run| {
            run.status != RunStatus::Queued
                && !cancelled_before_start(run)
                && is_scheduled_fresh_run(run, items)
        })
        .map(|run| scheduled_run_task_id(run, items))
        .collect();
    // A fresh-session schedule that launched the thread sent its first run
    // without `freshContext`; once another run continued that session, it is the
    // thread's conversation.
    let started_by_schedule = |thread: &ProviderThread| {
        records.runs.iter().any(|run| {
            Some(run.ordinal) == thread.first_run_ordinal
                && (is_scheduled_fresh_run(run, items)
                    || (run.ordinal == 1
                        && thread.last_run_ordinal == Some(run.ordinal)
                        && fresh_schedules.contains(&scheduled_run_task_id(run, items))))
        })
    };
    let active = active_provider_thread(records)?;
    let boundary = context_boundary_ordinal(records);
    // A pre-clear session that is still alive (background work) can become
    // active again on its updates.
    if !started_by_schedule(active) && !provider_thread_predates_boundary(active, boundary) {
        return Some(active);
    }
    let mut latest: Option<&ProviderThread> = None;
    for thread in &records.provider_threads {
        if thread.app_thread_id.as_ref() == Some(&records.thread.id)
            && thread.owner_node_id.is_none()
            && thread.last_run_ordinal.is_some()
            && !provider_thread_predates_boundary(thread, boundary)
            && !started_by_schedule(thread)
            && latest.is_none_or(|latest| thread.last_run_ordinal > latest.last_run_ordinal)
        {
            latest = Some(thread);
        }
    }
    latest.or(Some(active))
}

/// The provider thread a run for this message starts on: wakes and fresh starts
/// act on the active session, a message continues the conversation, and a
/// delegated task's completion goes back to the session its dispatching run ran
/// on (`dispatchProviderThread`).
#[must_use]
pub fn dispatch_provider_thread<'a>(
    records: &'a ThreadRecords,
    message: &Message,
    fresh_context: bool,
) -> Option<&'a ProviderThread> {
    if fresh_context || matches!(message.notification, Some(Some(_))) {
        return active_provider_thread(records);
    }
    let parent_thread = match &message.delegated_completion {
        Some(Some(completion)) => records
            .runs
            .iter()
            .find(|run| run.id == completion.parent_run_id)
            .and_then(|run| provider_thread_for_run(&records.provider_threads, run)),
        _ => None,
    };
    match parent_thread {
        Some(thread)
            if !provider_thread_predates_boundary(thread, context_boundary_ordinal(records)) =>
        {
            Some(thread)
        }
        _ => conversation_provider_thread(records),
    }
}

/// The thread's own root provider threads of one instance, latest first
/// (`rootProviderThreadsForProvider`). Needs `provider_threads`, `runs` and
/// `turn_items`.
#[must_use]
pub fn root_provider_threads_for_provider<'a>(
    records: &'a ThreadRecords,
    provider_instance_id: &str,
    retired_by_compaction: &[&ProviderThreadId],
) -> Vec<&'a ProviderThread> {
    let boundary = context_boundary_ordinal(records);
    let mut roots: Vec<&ProviderThread> = records
        .provider_threads
        .iter()
        .filter(|thread| {
            thread.provider_instance_id.as_str() == provider_instance_id
                && thread.app_thread_id.as_ref() == Some(&records.thread.id)
                && thread.owner_node_id.is_none()
                && !provider_thread_predates_boundary(thread, boundary)
                && !retired_by_compaction.contains(&&thread.id)
        })
        .collect();
    roots.sort_by(|left, right| {
        (right.last_run_ordinal.unwrap_or(0), right.updated_at)
            .cmp(&(left.last_run_ordinal.unwrap_or(0), left.updated_at))
    });
    roots
}

/// The newest run whose prompt this provider thread holds
/// (`lastDeliveredRunForProviderThread`). Needs `runs` and `provider_turns`.
#[must_use]
pub fn last_delivered_run_for_provider_thread<'a>(
    records: &'a ThreadRecords,
    provider_thread_id: &ProviderThreadId,
) -> Option<&'a Run> {
    records.runs.iter().rfind(|run| {
        is_handoff_source_run(run)
            && run.provider_thread_id.as_ref() == Some(provider_thread_id)
            && (run.status == RunStatus::Completed
                || records.provider_turns.iter().any(|turn| {
                    turn.run_attempt_id == run.active_attempt_id && is_delivered_provider_turn(turn)
                }))
    })
}

/// Where a fork or merge takes its source from, given the source run
/// (`contextSourcePointForRun`). Needs `provider_threads`, `provider_turns` and
/// `attempts`.
#[must_use]
pub fn context_source_point_for_run(records: &ThreadRecords, run: &Run) -> SourcePoint {
    let thread_ref = provider_thread_for_run(&records.provider_threads, run)
        .and_then(|thread| thread.native_thread_ref.clone());
    let turn_ref =
        provider_turn_for_run(records, run).and_then(|turn| turn.native_turn_ref.clone());
    SourcePoint {
        thread_id: records.thread.id.clone(),
        run_id: Some(Some(run.id.clone())),
        checkpoint_id: run.checkpoint_id.clone().map(Some),
        turn_item_id: None,
        provider_thread_ref: thread_ref.map(Some),
        provider_turn_ref: turn_ref.map(Some),
    }
}

fn is_pending_into(
    transfer: &ContextTransfer,
    kind: TransferType,
    records: &ThreadRecords,
) -> bool {
    transfer.r#type == kind
        && transfer.target_thread_id == records.thread.id
        && transfer.status == TransferStatus::Pending
}

/// `pendingForkTransferForThread`. Needs `context_transfers`.
#[must_use]
pub fn pending_fork_transfer(records: &ThreadRecords) -> Option<&ContextTransfer> {
    records
        .context_transfers
        .iter()
        .find(|transfer| is_pending_into(transfer, TransferType::Fork, records))
}

/// `pendingMergeBackTransfersForThread`. Needs `context_transfers`.
#[must_use]
pub fn pending_merge_back_transfers(records: &ThreadRecords) -> Vec<&ContextTransfer> {
    records
        .context_transfers
        .iter()
        .filter(|transfer| is_pending_into(transfer, TransferType::MergeBack, records))
        .collect()
}

/// The last updated; of equals, the one listed last (`latestContextTransfer`).
#[must_use]
pub fn latest_context_transfer<'a>(
    transfers: &[&'a ContextTransfer],
) -> Option<&'a ContextTransfer> {
    transfers
        .iter()
        .copied()
        .max_by_key(|transfer| transfer.updated_at)
}

/// A fork transfer still pending when a fresh run starts would bring the
/// parent's context back (`forkTransferSupersededEvent`).
#[must_use]
pub fn fork_transfer_superseded_event(
    transfer: &ContextTransfer,
    run_id: RunId,
    provider_instance_id: ProviderInstanceId,
    now: Timestamp,
) -> EventDraft {
    let mut superseded = transfer.clone();
    superseded.status = TransferStatus::Superseded;
    superseded.error = Some("Superseded by a fresh session.".to_owned());
    superseded.updated_at = now;
    let mut event = EventDraft::new(
        transfer.target_thread_id.clone(),
        now,
        EventBody::ContextTransferUpdated(Box::new(superseded)),
    );
    event.run_id = Some(run_id);
    event.provider_instance_id = Some(provider_instance_id);
    event
}

/// Whether an imported thread's history goes to the provider with the first run
/// (`shouldPrepareLegacyImportHandoff`).
#[must_use]
pub fn should_prepare_legacy_import_handoff(
    history_origin: Option<HistoryOrigin>,
    has_native_history: bool,
    has_completed_run: bool,
    legacy_import_item_count: usize,
) -> bool {
    history_origin == Some(HistoryOrigin::V1Import)
        && !has_native_history
        && !has_completed_run
        && legacy_import_item_count > 0
}

/// `appendContextHandoffId`: added once, keeping the order.
#[must_use]
pub fn append_context_handoff_id(
    handoff_ids: &[ContextHandoffId],
    handoff_id: Option<&ContextHandoffId>,
) -> Vec<ContextHandoffId> {
    let mut ids: Vec<ContextHandoffId> = Vec::new();
    let Some(added) = handoff_id else {
        return handoff_ids.to_vec();
    };
    for id in handoff_ids.iter().chain([added]) {
        if !ids.contains(id) {
            ids.push(id.clone());
        }
    }
    ids
}
