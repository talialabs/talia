//! When a task runs next: `scheduledTasks/Schedule.ts`.
//!
//! A time without a zone, and the wall clock of a fixed time, are read in the
//! zone the caller passes (upstream: the server's).

use talia_contracts_rpc::{
    ScheduledTaskSchedule, ScheduledTaskScheduleFixedTime, ScheduledTaskScheduleInterval,
};
use talia_prims::datetime::{Disambiguation, Parts, date_parse_in};
use talia_prims::{DateTimeUtc, Zone, js};

/// The shortest interval, `MIN_SCHEDULED_TASK_INTERVAL_MS`.
const MIN_INTERVAL_MS: i64 = 60_000;

/// How late a fixed time still runs.
const MISSED_FIXED_TIME_GRACE_MS: i64 = 10 * 60_000;

/// A wall-clock time of day.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TimeOfDay {
    pub hour: i64,
    pub minute: i64,
}

/// `H:MM` or `HH:MM` (`parseTimeOfDay`).
#[must_use]
pub fn parse_time_of_day(value: &str) -> Option<TimeOfDay> {
    let (hour, minute) = js::trim(value).split_once(':')?;
    let hour = match hour.as_bytes() {
        [ones @ b'0'..=b'9'] => i64::from(ones - b'0'),
        [tens @ (b'0' | b'1'), ones @ b'0'..=b'9'] => {
            i64::from(tens - b'0') * 10 + i64::from(ones - b'0')
        }
        [b'2', ones @ b'0'..=b'3'] => 20 + i64::from(ones - b'0'),
        _ => return None,
    };
    let minute = match minute.as_bytes() {
        [tens @ b'0'..=b'5', ones @ b'0'..=b'9'] => {
            i64::from(tens - b'0') * 10 + i64::from(ones - b'0')
        }
        _ => return None,
    };
    Some(TimeOfDay { hour, minute })
}

fn interval_millis(schedule: &ScheduledTaskScheduleInterval) -> i64 {
    i64::try_from(schedule.every_ms)
        .unwrap_or(i64::MAX)
        .max(MIN_INTERVAL_MS)
}

/// The weekdays a fixed time is held to; `None` for every day.
fn weekdays(schedule: &ScheduledTaskScheduleFixedTime) -> Option<&[u64]> {
    let days = schedule.weekdays.as_ref()?.as_deref()?;
    (!days.is_empty()).then_some(days)
}

/// The first occurrence after `from` (`nextScheduledRunAt`). An interval
/// counts from the slot that was due, when there is one, and skips the slots
/// that have passed.
#[must_use]
pub fn next_scheduled_run_at(
    schedule: &ScheduledTaskSchedule,
    from: DateTimeUtc,
    interval_due_at: Option<DateTimeUtc>,
    zone: &Zone,
) -> Option<DateTimeUtc> {
    match schedule {
        ScheduledTaskSchedule::Webhook(_) => None,
        ScheduledTaskSchedule::Once(once) => {
            DateTimeUtc::parse_in(&once.run_at, zone).filter(|at| *at > from)
        }
        ScheduledTaskSchedule::Interval(interval) => {
            let every = interval_millis(interval);
            let Some(due) = interval_due_at else {
                return from.checked_add_millis(every);
            };
            let elapsed = from.millis() - due.millis();
            if elapsed < 0 {
                return Some(due);
            }
            from.checked_add_millis(every - elapsed % every)
        }
        ScheduledTaskSchedule::FixedTime(fixed) => next_fixed_time(fixed, from, zone),
    }
}

fn next_fixed_time(
    schedule: &ScheduledTaskScheduleFixedTime,
    from: DateTimeUtc,
    zone: &Zone,
) -> Option<DateTimeUtc> {
    let time = parse_time_of_day(&schedule.time_of_day)?;
    let allowed = weekdays(schedule);
    let today = zone.parts(from);
    (-1..=7).find_map(|offset: i64| {
        let week_day = (today.week_day + offset + 7) % 7;
        if let Some(days) = allowed
            && !days.iter().any(|day| i64::try_from(*day) == Ok(week_day))
        {
            return None;
        }
        // Day and time together, so the zone resolves once, for the final
        // wall time.
        let wall = Parts {
            day: today.day + offset,
            hour: time.hour,
            minute: time.minute,
            second: 0,
            millisecond: 0,
            ..today
        };
        zone.resolve(wall, Disambiguation::Compatible)
            .filter(|candidate| *candidate > from)
    })
}

/// The weekdays as a set, empty for every day (`weekdayKey`).
fn weekday_set(schedule: &ScheduledTaskScheduleFixedTime) -> Vec<u64> {
    let mut days = weekdays(schedule).map(<[u64]>::to_vec).unwrap_or_default();
    days.sort_unstable();
    days.dedup();
    if days.len() == 7 {
        days.clear();
    }
    days
}

/// Whether two schedules say the same, so that a pending run is kept
/// (`isSameSchedule`).
#[must_use]
pub fn is_same_schedule(a: &ScheduledTaskSchedule, b: &ScheduledTaskSchedule, zone: &Zone) -> bool {
    use ScheduledTaskSchedule as Kind;
    match (a, b) {
        (Kind::Interval(a), Kind::Interval(b)) => interval_millis(a) == interval_millis(b),
        (Kind::Webhook(_), Kind::Webhook(_)) => true,
        (Kind::Once(a), Kind::Once(b)) => {
            let at = date_parse_in(&a.run_at, zone);
            at.is_some() && at == date_parse_in(&b.run_at, zone)
        }
        (Kind::FixedTime(a), Kind::FixedTime(b)) => {
            let time = parse_time_of_day(&a.time_of_day);
            time.is_some()
                && time == parse_time_of_day(&b.time_of_day)
                && weekday_set(a) == weekday_set(b)
        }
        _ => false,
    }
}

/// A fixed time the server was too late for (`isMissedFixedTimeRun`).
#[must_use]
pub fn is_missed_fixed_time_run(
    schedule: &ScheduledTaskSchedule,
    due_at: DateTimeUtc,
    now: DateTimeUtc,
) -> bool {
    matches!(schedule, ScheduledTaskSchedule::FixedTime(_))
        && now.millis() - due_at.millis() > MISSED_FIXED_TIME_GRACE_MS
}

/// The fixed-time slot that `now` is no more than the grace period past
/// (`currentFixedTimeSlot`).
#[must_use]
pub fn current_fixed_time_slot(
    schedule: &ScheduledTaskSchedule,
    now: DateTimeUtc,
    zone: &Zone,
) -> Option<DateTimeUtc> {
    let ScheduledTaskSchedule::FixedTime(fixed) = schedule else {
        return None;
    };
    // The search starts after `from`, so start just before the earliest slot
    // still on time.
    let from = now.checked_add_millis(-(MISSED_FIXED_TIME_GRACE_MS + 1))?;
    next_fixed_time(fixed, from, zone).filter(|slot| *slot <= now)
}
