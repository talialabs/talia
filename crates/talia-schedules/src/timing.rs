//! The next run of a task, as its row stores it.

use talia_contracts_rpc::ScheduledTaskSchedule;
use talia_prims::{DateTimeUtc, Zone};

use crate::error::TaskError;
use crate::schedule::next_scheduled_run_at;

/// `nextRunAt`: none when the task is off or the time has no ISO form. An
/// interval keeps the cadence of `interval_due_at`, the slot that was due.
pub(crate) fn next_run_at(
    enabled: bool,
    schedule: &ScheduledTaskSchedule,
    from: DateTimeUtc,
    interval_due_at: Option<&str>,
    zone: &Zone,
) -> Option<String> {
    if !enabled {
        return None;
    }
    let due = interval_due_at
        .filter(|_| matches!(schedule, ScheduledTaskSchedule::Interval(_)))
        .and_then(|text| DateTimeUtc::parse_in(text, zone));
    next_scheduled_run_at(schedule, from, due, zone).map(DateTimeUtc::format_iso)
}

/// An enabled one-time task with a past time would never run, so saving it is
/// an error (`requireFutureOnce`).
pub(crate) fn require_future_once(
    enabled: bool,
    schedule: &ScheduledTaskSchedule,
    now: DateTimeUtc,
    task_id: &str,
    zone: &Zone,
) -> Result<(), TaskError> {
    let once = matches!(schedule, ScheduledTaskSchedule::Once(_));
    if enabled && once && next_run_at(enabled, schedule, now, None, zone).is_none() {
        return Err(TaskError::of(
            task_id,
            "The run time has passed. Pick a time in the future.",
        ));
    }
    Ok(())
}
