//! Which run the thread presents as its latest (the web app's `deriveThreadStructureRuntime`),
//! which the usage-limit notice and the task list's line both ask.

use crate::time::millis;
use crate::wire::Run;

pub(super) fn at_work(run: &Run) -> bool {
    matches!(
        run.status.as_str(),
        "preparing" | "starting" | "running" | "waiting"
    )
}

pub(super) fn newest<'a>(runs: impl Iterator<Item = &'a Run>) -> Option<&'a Run> {
    runs.fold(None, |newest, run| match newest {
        Some(newest) if newest.ordinal >= run.ordinal => Some(newest),
        _ => Some(run),
    })
}

/// A limited run keeps its place when the runs after it never started
/// (`usageLimitRunPresentedAsLatest`). `limited` says that a usage limit ended a failed run.
pub(super) fn kept_limited(runs: &[Run], limited: impl Fn(&Run) -> bool) -> Option<&Run> {
    latest_executed(runs).filter(|run| {
        run.status == "failed"
            && limited(run)
            && runs.iter().any(|other| other.ordinal > run.ordinal)
    })
}

/// The newest run that stands in the thread: not one a held queue keeps back, nor one that was
/// steered into an earlier run.
pub(super) fn listed(runs: &[Run]) -> Option<&Run> {
    newest(runs.iter().filter(|run| {
        !(run.status == "queued" && run.queue_held == Some(true)) && !outlived(run, runs)
    }))
}

/// `latestExecutedRun`: held queues can run out of the order of their ordinals.
pub(super) fn latest_executed(runs: &[Run]) -> Option<&Run> {
    let end = |run: &Run| {
        let at = run.completed_at.as_deref().and_then(millis);
        (at.unwrap_or(i64::MAX), run.ordinal)
    };
    let ran = runs.iter().filter(|run| {
        run.status != "queued" && !(run.status == "cancelled" && run.started_at.is_none())
    });
    ran.max_by_key(|run| end(run))
}

/// Steering a queued message cancels its run before it starts and gives the message to the earlier
/// run, which outlives the cancellation and then presents as the latest.
fn outlived(run: &Run, runs: &[Run]) -> bool {
    let cancelled = run.completed_at.as_deref().and_then(millis);
    let Some(cancelled) = cancelled else {
        return false;
    };
    run.status == "cancelled"
        && run.started_at.is_none()
        && runs.iter().any(|earlier| {
            earlier.ordinal < run.ordinal
                && earlier.status != "queued"
                && (earlier.completed_at.as_deref().and_then(millis))
                    .is_none_or(|done| done >= cancelled)
        })
}
