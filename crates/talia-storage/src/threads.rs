//! What the threads of a worktree say about it: whether one still works, and
//! whose it is (`storageCleanupThreadIdle`, `worktreeOwner` and
//! `worktreeSettlementChain` in `storageCleanup.ts`).

use std::collections::{HashMap, HashSet};

use talia_contracts::{
    OrchestrationV2AppThreadLineageRelationshipToParent as Relationship,
    OrchestrationV2ProviderFailureClass as FailureClass, OrchestrationV2ShellThreadStatus,
    OrchestrationV2ThreadShellSettledOverride as Settled,
};
use talia_model::{RunStatus, ThreadId, ThreadShell, Timestamp};

use crate::rules::DAY_MS;

/// `QUEUED_TURN_START_GRACE_MS` of `Orchestrator.ts`.
const QUEUED_TURN_MS: i64 = 2 * 60 * 1000;
/// The longest usage limits last a week.
const LIMITED_MS: i64 = 8 * DAY_MS;

fn millis(at: Option<Option<Timestamp>>) -> Option<i64> {
    at.flatten().map(Timestamp::epoch_millis)
}

fn run_times(thread: &ThreadShell) -> [Option<i64>; 3] {
    [
        millis(thread.latest_run_requested_at),
        millis(thread.latest_run_started_at),
        millis(thread.latest_run_completed_at),
    ]
}

fn run_status(thread: &ThreadShell) -> Option<RunStatus> {
    match &thread.status {
        OrchestrationV2ShellThreadStatus::Idle(_) => None,
        OrchestrationV2ShellThreadStatus::OrchestrationV2RunStatus(status) => Some(*status),
    }
}

/// A message was sent and its run is not there yet (`threadHasQueuedTurnStart`).
fn has_queued_turn(thread: &ThreadShell, now: i64) -> bool {
    let Some(sent) = thread.latest_user_message_at.map(Timestamp::epoch_millis) else {
        return false;
    };
    if run_status(thread) == Some(RunStatus::Failed) || (now - sent).abs() > QUEUED_TURN_MS {
        return false;
    }
    thread.latest_run_id.is_none() || run_times(thread).iter().flatten().all(|at| *at < sent)
}

/// A usage limit stopped it, so its work is still ahead of it. Upstream looks at
/// when the limit resets and whether the server goes on by itself; here such a
/// worktree stays for as long as a limit can last, whatever is known.
fn is_limited(thread: &ThreadShell, now: i64) -> bool {
    if run_status(thread) != Some(RunStatus::Failed)
        || thread.last_error_class.flatten() != Some(FailureClass::UsageLimit)
        || thread.archived_at.is_some()
        || thread.settled_override == Some(Settled::Settled)
    {
        return false;
    }
    let [requested, _, completed] = run_times(thread);
    let stopped = completed.or(requested);
    let stopped = stopped.unwrap_or_else(|| thread.updated_at.epoch_millis());
    let recovery = thread.limit_recovery.as_ref().and_then(Option::as_ref);
    let waits =
        recovery.is_some_and(|recovery| Some(&recovery.run_id) == thread.latest_run_id.as_ref());
    waits || now - stopped < LIMITED_MS
}

/// Nothing runs in the thread or is about to.
#[must_use]
pub fn is_idle(thread: &ThreadShell, now: i64) -> bool {
    let is_at_rest = match run_status(thread) {
        None => true,
        Some(status) => matches!(
            status,
            RunStatus::Completed
                | RunStatus::Interrupted
                | RunStatus::Failed
                | RunStatus::Cancelled
                | RunStatus::RolledBack
        ),
    };
    is_at_rest
        && thread.active_run_id.is_none()
        && thread.pending_background_tasks.is_empty()
        && thread.pending_runtime_request.is_none()
        && !has_queued_turn(thread, now)
        && !is_limited(thread, now)
}

/// Reading the thread again or its pull request is no activity.
#[must_use]
pub fn activity_at(thread: &ThreadShell) -> i64 {
    run_times(thread)
        .into_iter()
        .chain([thread.latest_user_message_at.map(Timestamp::epoch_millis)])
        .flatten()
        .fold(thread.created_at.epoch_millis(), i64::max)
}

/// The thread that a worktree belongs to when the others in it are its
/// subagents and side chats, and theirs.
#[must_use]
pub fn owner(threads: &[ThreadShell]) -> Option<&ThreadShell> {
    if let [only] = threads {
        return Some(only);
    }
    let by_id: HashMap<&ThreadId, &ThreadShell> =
        threads.iter().map(|thread| (&thread.id, thread)).collect();
    let parent = |thread: &ThreadShell| {
        let id = thread.lineage.parent_thread_id.as_ref()?;
        by_id.get(id).copied()
    };
    let mut tops = threads.iter().filter(|thread| parent(thread).is_none());
    let (Some(owner), None) = (tops.next(), tops.next()) else {
        return None;
    };
    for thread in threads {
        let mut current = thread;
        let mut seen = HashSet::new();
        while current.id != owner.id {
            let is_part = current.lineage.relationship_to_parent == Some(Relationship::Subagent)
                || current.lineage.side_chat == Some(Some(true));
            if !seen.insert(&current.id)
                || !is_part
                || current.lineage.root_thread_id != owner.lineage.root_thread_id
            {
                return None;
            }
            current = parent(current)?;
        }
    }
    Some(owner)
}

/// The next thread to look at to know since when a thread is settled.
pub(crate) enum Settlement {
    Since(i64),
    /// A subagent's thread is settled with its parent.
    AsParent(ThreadId),
    No,
}

pub(crate) fn settlement(thread: &ThreadShell) -> Settlement {
    if let Some(at) = thread.settled_at {
        return Settlement::Since(at.epoch_millis());
    }
    let follows = thread.lineage.relationship_to_parent == Some(Relationship::Subagent)
        && thread.settled_override != Some(Settled::Active)
        && thread.pinned_at.flatten().is_none();
    match &thread.lineage.parent_thread_id {
        Some(parent) if follows => Settlement::AsParent(parent.clone()),
        _ => Settlement::No,
    }
}
