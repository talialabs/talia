//! Runs: ordinals and the predicates decisions make about them.

use talia_contracts::{
    OrchestrationV2RuntimeRequestStatus as RequestStatus,
    OrchestrationV2SubagentStatus as SubagentStatus,
    OrchestrationV2ThreadLaunchWorkspaceStrategy as WorkspaceStrategy,
};
use talia_model::{Run, RunStatus, RuntimeRequest, Thread};

/// Run ordinals can skip values: a queued run moves past newer runs when it
/// starts (`Orchestrator.ts:718`).
#[must_use]
pub fn next_run_ordinal(runs: &[Run]) -> u64 {
    runs.iter().map(|run| run.ordinal).max().unwrap_or(0) + 1
}

/// A run that still owns the thread's provider turn (`CommandPolicy.ts`,
/// `isActiveRun`).
#[must_use]
pub fn is_active_run(run: &Run) -> bool {
    matches!(
        run.status,
        RunStatus::Preparing | RunStatus::Starting | RunStatus::Running | RunStatus::Waiting
    )
}

/// Waiting runs only drain post-terminal output; their agent turn is over and
/// still needs a wake (`Orchestrator.ts`, `isLiveRun`).
#[must_use]
pub fn is_live_run(run: &Run) -> bool {
    matches!(
        run.status,
        RunStatus::Preparing | RunStatus::Starting | RunStatus::Running
    )
}

#[must_use]
pub fn has_live_run(runs: &[Run]) -> bool {
    runs.iter().any(is_live_run)
}

/// Unstarted runs have no lost work to continue, except prepared continuations
/// carrying a source run (`RestartBackgroundNote.ts`, `neverStarted`).
#[must_use]
pub fn never_started(run: &Run) -> bool {
    run.started_at.is_none() && !matches!(run.restart_continuation_of_run_id, Some(Some(_)))
}

/// Restart-cancelled unstarted runs supersede nothing; user-stopped unstarted
/// runs do (`RestartBackgroundNote.ts`, `cancelledBeforeStart`).
#[must_use]
pub fn cancelled_before_start(run: &Run) -> bool {
    run.status == RunStatus::Cancelled && never_started(run)
}

/// Held queues can execute out of ordinal order; unfinished runs count as
/// latest (`shared/orchestrationV2ThreadError.ts`, `runRanAfter`).
#[must_use]
pub fn run_ran_after(run: &Run, other: &Run) -> bool {
    match (run.completed_at, other.completed_at) {
        (None, None) => run.ordinal > other.ordinal,
        (None, Some(_)) => true,
        (Some(_), None) => false,
        (Some(end), Some(other_end)) if end == other_end => run.ordinal > other.ordinal,
        (Some(end), Some(other_end)) => end > other_end,
    }
}

/// The run that last reached the provider, or is about to
/// (`shared/orchestrationV2ThreadError.ts`, `latestExecutedRun`).
#[must_use]
pub fn latest_executed_run(runs: &[Run]) -> Option<&Run> {
    let mut latest: Option<&Run> = None;
    for run in runs {
        if run.status == RunStatus::Queued
            || (run.status == RunStatus::Cancelled && run.started_at.is_none())
        {
            continue;
        }
        if latest.is_none_or(|latest| run_ran_after(run, latest)) {
            latest = Some(run);
        }
    }
    latest
}

/// The run a follow-up to a finished child binds to: the latest active one,
/// else the last that ran (`CommandPolicy.ts`, `followUpOwnerRun`).
#[must_use]
pub fn follow_up_owner_run(runs: &[Run]) -> Option<&Run> {
    let mut active: Option<&Run> = None;
    for run in runs.iter().filter(|run| is_active_run(run)) {
        if active.is_none_or(|best| run.ordinal > best.ordinal) {
            active = Some(run);
        }
    }
    active.or_else(|| latest_executed_run(runs))
}

/// The highest ordinal among the runs that started or can have
/// (`Orchestrator.ts`, `latestStartedRun`).
#[must_use]
pub fn latest_started_run(runs: &[Run]) -> Option<&Run> {
    let mut latest: Option<&Run> = None;
    for run in runs {
        if run.status != RunStatus::Queued
            && !cancelled_before_start(run)
            && latest.is_none_or(|latest| run.ordinal > latest.ordinal)
        {
            latest = Some(run);
        }
    }
    latest
}

/// The newest completed run that has a checkpoint (`Orchestrator.ts`,
/// `latestStableRun`).
#[must_use]
pub fn latest_stable_run(runs: &[Run]) -> Option<&Run> {
    let mut latest: Option<&Run> = None;
    for run in runs {
        if run.status == RunStatus::Completed
            && run.checkpoint_id.is_some()
            && latest.is_none_or(|latest| run.ordinal > latest.ordinal)
        {
            latest = Some(run);
        }
    }
    latest
}

/// Whether a run's conversation can be handed to another provider
/// (`Orchestrator.ts`, `isHandoffSourceRun`).
#[must_use]
pub fn is_handoff_source_run(run: &Run) -> bool {
    matches!(
        run.status,
        RunStatus::Completed | RunStatus::Failed | RunStatus::Interrupted
    ) || (run.status == RunStatus::Cancelled && run.started_at.is_some())
}

/// Unfinished runs (including queued) or open requests block moving a thread
/// to another project (`Orchestrator.ts`, `threadHasUnfinishedWork`).
#[must_use]
pub fn thread_has_unfinished_work(runs: &[Run], runtime_requests: &[RuntimeRequest]) -> bool {
    runs.iter().any(|run| {
        !matches!(
            run.status,
            RunStatus::Completed
                | RunStatus::Failed
                | RunStatus::Cancelled
                | RunStatus::Interrupted
                | RunStatus::RolledBack
        )
    }) || runtime_requests
        .iter()
        .any(|request| request.status == RequestStatus::Pending)
}

fn prepares_worktree(run: &Run) -> bool {
    matches!(
        run.workspace_preparation,
        Some(Some(WorkspaceStrategy::Worktree(_)))
    )
}

/// Failed worktree setup keeps the queue held so queued messages cannot start
/// in the project checkout. A run that started had its worktree, so ending it
/// later is not a failed setup (`Orchestrator.ts`, `worktreeSetupPending`).
#[must_use]
pub fn worktree_setup_pending(thread: &Thread, runs: &[Run]) -> bool {
    thread.worktree_path.is_none()
        && runs.iter().any(|run| {
            matches!(run.status, RunStatus::Failed | RunStatus::Interrupted)
                && run.started_at.is_none()
                && prepares_worktree(run)
        })
}

/// Work started now would run in the project checkout, not the worktree the
/// thread asked for (`shared/orchestrationV2ThreadError.ts`,
/// `orchestrationV2WorktreePending`).
#[must_use]
pub fn worktree_pending(worktree_path: Option<&str>, runs: &[Run]) -> bool {
    worktree_path.is_none()
        && latest_executed_run(runs).is_some_and(|latest| {
            matches!(
                latest.status,
                RunStatus::Preparing | RunStatus::Failed | RunStatus::Interrupted
            ) && latest.started_at.is_none()
                && prepares_worktree(latest)
        })
}

/// What a delegated task's status becomes when its run ends this way, `None`
/// while the run goes on (`Orchestrator.ts`, `delegatedTaskTerminalStatus`).
#[must_use]
pub fn delegated_task_terminal_status(status: RunStatus) -> Option<SubagentStatus> {
    match status {
        RunStatus::Completed => Some(SubagentStatus::Completed),
        RunStatus::Failed => Some(SubagentStatus::Failed),
        RunStatus::Cancelled | RunStatus::RolledBack => Some(SubagentStatus::Cancelled),
        RunStatus::Interrupted => Some(SubagentStatus::Interrupted),
        RunStatus::Preparing
        | RunStatus::Queued
        | RunStatus::Starting
        | RunStatus::Running
        | RunStatus::Waiting => None,
    }
}

/// `Orchestrator.ts`, `isTerminalDelegatedTaskStatus`.
#[must_use]
pub fn is_terminal_delegated_task_status(status: SubagentStatus) -> bool {
    matches!(
        status,
        SubagentStatus::Completed
            | SubagentStatus::Failed
            | SubagentStatus::Cancelled
            | SubagentStatus::Interrupted
    )
}
