//! Which conversation a message continues: `contextBoundary.ts` and the
//! provider thread helpers of `Orchestrator.ts:1752-1893`.

use std::cmp::Reverse;
use std::collections::HashSet;

use talia_contracts::{OrchestrationV2UserMessageInputIntent as InputIntent, ScheduledTaskId};
use talia_model::*;
use talia_rules::cancelled_before_start;

use crate::refuse::value;

/// The schedule that sent the run's prompt, when one did
/// (`scheduledRunTaskId`): from the run's first prompt, since a steering
/// restart replaces `user_message_id`.
fn scheduled_run_task_id<'a>(run: &Run, items: &'a [TurnItem]) -> Option<&'a ScheduledTaskId> {
    let prompts = || {
        items.iter().filter_map(|item| match item {
            TurnItem::UserMessage(item)
                if matches!(
                    item.input_intent,
                    InputIntent::TurnStart | InputIntent::QueuedTurn
                ) =>
            {
                Some(item.as_ref())
            }
            _ => None,
        })
    };
    let of_run = prompts()
        .filter(|item| item.run_id.as_ref() == Some(&run.id))
        .min_by_key(|item| item.ordinal);
    let first = of_run.or_else(|| prompts().find(|item| item.message_id == run.user_message_id))?;
    value(&first.scheduled_task_id)
}

/// A fresh-session schedule run starts a side conversation; the thread's own
/// one continues past it (`isScheduledFreshRun`).
fn is_scheduled_fresh_run(run: &Run, items: &[TurnItem]) -> bool {
    run.fresh_context == Some(Some(true)) && scheduled_run_task_id(run, items).is_some()
}

/// Whether both runs were sent by the same schedule.
pub(crate) fn sent_by_schedule(run: &Run, items: &[TurnItem], task: &ScheduledTaskId) -> bool {
    scheduled_run_task_id(run, items) == Some(task)
}

/// Ordinal of the latest started, not rolled back, fresh-context run; 0 without
/// one. Runs before it never reach a provider again (`contextBoundaryOrdinal`).
pub(crate) fn context_boundary(records: &ThreadRecords) -> u64 {
    let starts_over = |run: &&Run| {
        run.fresh_context == Some(Some(true))
            && !matches!(run.status, RunStatus::Queued | RunStatus::RolledBack)
            && !cancelled_before_start(run)
            && !is_scheduled_fresh_run(run, &records.turn_items)
    };
    let runs = records.runs.iter().filter(starts_over);
    runs.map(|run| run.ordinal).max().unwrap_or(0)
}

/// Threads with no started run (imported, or reserved by another queued run)
/// never cross the boundary (`providerThreadPredatesBoundary`).
fn predates(thread: &ProviderThread, boundary: u64) -> bool {
    boundary > 0
        && thread
            .first_run_ordinal
            .is_none_or(|first| first < boundary)
}

pub(crate) fn active_provider_thread(records: &ThreadRecords) -> Option<&ProviderThread> {
    let active = records.thread.active_provider_thread_id.as_ref()?;
    records.provider_threads.iter().find(|t| &t.id == active)
}

/// Its own conversation's threads, not those of subagents.
fn is_root(records: &ThreadRecords, thread: &ProviderThread) -> bool {
    thread.app_thread_id.as_ref() == Some(&records.thread.id) && thread.owner_node_id.is_none()
}

/// The provider thread a message continues: the active one, unless a
/// fresh-session schedule run started it or it predates the latest fresh start
/// (`conversationProviderThread`).
pub(crate) fn conversation_provider_thread(records: &ThreadRecords) -> Option<&ProviderThread> {
    let active = active_provider_thread(records)?;
    let items = &records.turn_items;
    let schedules: HashSet<&ScheduledTaskId> = records
        .runs
        .iter()
        .filter(|run| run.status != RunStatus::Queued && !cancelled_before_start(run))
        .filter(|run| is_scheduled_fresh_run(run, items))
        .filter_map(|run| scheduled_run_task_id(run, items))
        .collect();
    // A fresh-session schedule that launched the thread sent its first run
    // without `freshContext`; once another run continued that session, it is the
    // thread's conversation.
    let started_by_schedule = |thread: &ProviderThread| {
        records.runs.iter().any(|run| {
            Some(run.ordinal) == thread.first_run_ordinal
                && (is_scheduled_fresh_run(run, items)
                    || (run.ordinal == 1
                        && thread.last_run_ordinal == Some(1)
                        && scheduled_run_task_id(run, items)
                            .is_some_and(|task| schedules.contains(task))))
        })
    };
    let boundary = context_boundary(records);
    if !started_by_schedule(active) && !predates(active, boundary) {
        return Some(active);
    }
    let mut others: Vec<&ProviderThread> = records
        .provider_threads
        .iter()
        .filter(|thread| {
            is_root(records, thread)
                && thread.last_run_ordinal.is_some()
                && !predates(thread, boundary)
                && !started_by_schedule(thread)
        })
        .collect();
    others.sort_by_key(|thread| Reverse(thread.last_run_ordinal));
    others.first().copied().or(Some(active))
}

/// The newest of the thread's own provider threads on an instance
/// (`rootProviderThreadsForProvider`, first of the list). `retired` are those
/// another one has compacted past.
pub(crate) fn latest_root_thread<'a>(
    records: &'a ThreadRecords,
    instance: &ProviderInstanceId,
    retired: &HashSet<ProviderThreadId>,
) -> Option<&'a ProviderThread> {
    let boundary = context_boundary(records);
    let mut threads: Vec<&ProviderThread> = records
        .provider_threads
        .iter()
        .filter(|thread| {
            &thread.provider_instance_id == instance
                && is_root(records, thread)
                && !predates(thread, boundary)
                && !retired.contains(&thread.id)
        })
        .collect();
    threads.sort_by_key(|thread| {
        Reverse((
            thread.last_run_ordinal.unwrap_or(0),
            thread.updated_at.epoch_millis(),
        ))
    });
    threads.first().copied()
}

/// Whether the thread's own conversation ran on more than one instance. Only
/// then can one session have compacted past another.
pub(crate) fn ran_on_several_instances(records: &ThreadRecords) -> bool {
    let roots = { records.provider_threads.iter() }.filter(|thread| is_root(records, thread));
    let instances: HashSet<_> = roots.map(|thread| &thread.provider_instance_id).collect();
    instances.len() > 1
}

/// Root provider threads another one has compacted past: resuming one would
/// bring back the history that compaction dropped
/// (`providerThreadsRetiredByCompaction`). `compactions` are the thread's
/// completed ones.
pub(crate) fn retired_by_compaction(
    records: &ThreadRecords,
    compactions: &[TurnItem],
) -> HashSet<ProviderThreadId> {
    let roots: Vec<&ProviderThread> = { records.provider_threads.iter() }
        .filter(|thread| is_root(records, thread))
        .collect();
    // Provider thread, and the newest run that compacted it.
    let mut compacted: Vec<(&ProviderThreadId, u64)> = Vec::new();
    for item in compactions {
        let TurnItem::Compaction(item) = item else {
            continue;
        };
        let root = roots
            .iter()
            .find(|root| Some(&root.id) == item.provider_thread_id.as_ref());
        // A fresh-session schedule run compacts its own side conversation.
        let run = records.runs.iter().find(|run| {
            Some(&run.id) == item.run_id.as_ref()
                && run.status != RunStatus::RolledBack
                && !is_scheduled_fresh_run(run, &records.turn_items)
        });
        if let (Some(root), Some(run)) = (root, run) {
            compacted.push((&root.id, run.ordinal));
        }
    }
    let last_ordinal = |thread: &ProviderThread| {
        // Imported, forked and rewound roots hold native history; pending
        // reservations do not.
        let native = thread.native_thread_ref.as_ref().map(|_| 0);
        thread.last_run_ordinal.or(native)
    };
    roots
        .iter()
        .filter(|root| {
            last_ordinal(root).is_some_and(|last| {
                { compacted.iter() }.any(|(id, ordinal)| **id != root.id && *ordinal > last)
            })
        })
        .map(|root| root.id.clone())
        .collect()
}
