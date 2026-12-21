//! The run a thread's list row shows as its latest
//! (`usageLimitRunPresentedAsLatest(…) ?? latestUnheldRun(…)`).

use talia_model::{ProviderSession, Run, RunStatus, TurnItem};

use crate::limits::blocked_run;

pub(crate) fn latest_run<'a>(
    runs: &'a [Run],
    items: &[TurnItem],
    session: Option<&ProviderSession>,
) -> Option<&'a Run> {
    let error = session.and_then(|session| session.last_error.as_deref());
    let limited = blocked_run(runs, items, error)
        .filter(|blocked| runs.iter().any(|run| run.ordinal > blocked.ordinal));
    limited.or_else(|| latest_unheld_run(runs))
}

fn latest_unheld_run(runs: &[Run]) -> Option<&Run> {
    let mut latest: Option<&Run> = None;
    for run in runs {
        let held = run.status == RunStatus::Queued && run.queue_held == Some(Some(true));
        if held || outlived_before_start(run, runs) {
            continue;
        }
        if latest.is_none_or(|latest| run.ordinal > latest.ordinal) {
            latest = Some(run);
        }
    }
    latest
}

/// Steering a queued message cancels its run before it starts and hands the
/// message to an earlier run, which then presents as latest.
fn outlived_before_start(run: &Run, runs: &[Run]) -> bool {
    let (RunStatus::Cancelled, None, Some(cancelled_at)) =
        (&run.status, run.started_at, run.completed_at)
    else {
        return false;
    };
    runs.iter().any(|other| {
        other.ordinal < run.ordinal
            && other.started_at.is_some()
            && other.completed_at.is_none_or(|at| at > cancelled_at)
    })
}
