//! Scheduled tasks: the list `scheduledTasks.subscribe` publishes, how the web app's settings write
//! it (`scheduledTasksSettings.logic.ts`), and what can be sent back.

use jiff::tz::TimeZone;
use serde_json::{Value, json};

use crate::own_words;
use crate::time::{self, Millis};

pub const SUBSCRIBE: &str = "scheduledTasks.subscribe";
pub const SET_ENABLED: &str = "scheduledTasks.setEnabled";
pub const RUN_NOW: &str = "scheduledTasks.runNow";
pub const DELETE: &str = "scheduledTasks.delete";

const MINUTE: Millis = 60_000;
const HOUR: Millis = 60 * MINUTE;
const DAY: Millis = 24 * HOUR;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Schedule {
    Interval {
        every_ms: i64,
    },
    /// `time_of_day` is `H:MM` in the server's zone; no weekdays means every day. 0 is Sunday.
    FixedTime {
        time_of_day: String,
        weekdays: Vec<u8>,
    },
    Once {
        run_at: Millis,
    },
    Webhook,
}

impl Schedule {
    fn read(value: &Value) -> Option<Self> {
        Some(match value["type"].as_str()? {
            "interval" => Self::Interval {
                every_ms: value["everyMs"].as_i64().filter(|every| *every > 0)?,
            },
            "fixed_time" => Self::FixedTime {
                time_of_day: value["timeOfDay"].as_str()?.to_owned(),
                weekdays: weekdays(&value["weekdays"]),
            },
            "once" => Self::Once {
                run_at: time::millis(value["runAt"].as_str()?)?,
            },
            "webhook" => Self::Webhook,
            _ => return None,
        })
    }
}

fn weekdays(value: &Value) -> Vec<u8> {
    let mut days: Vec<u8> = (value.as_array().into_iter().flatten())
        .filter_map(|day| u8::try_from(day.as_u64()?).ok())
        .filter(|day| *day <= 6)
        .collect();
    days.sort_unstable();
    days.dedup();
    days
}

/// The last run, or the message of it that still waits behind a turn.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Run {
    #[default]
    Never,
    Queued,
    Running,
    Succeeded,
    Failed,
}

impl Run {
    /// The badge of the row; a task that never ran has none.
    #[must_use]
    pub fn label(self) -> Option<&'static str> {
        match self {
            Self::Never => None,
            Self::Queued => Some("Queued"),
            Self::Running => Some("Running"),
            Self::Succeeded => Some("Succeeded"),
            Self::Failed => Some("Failed"),
        }
    }

    /// `reportedScheduledRunStatus`.
    fn read(task: &Value) -> Self {
        match task["lastRunStatus"].as_str() {
            Some("running") => Self::Running,
            Some("failed") => Self::Failed,
            Some("succeeded") if task["lastRunQueued"] == true => Self::Queued,
            Some("succeeded") if task["lastRunInProgress"] == true => Self::Running,
            Some("succeeded") => Self::Succeeded,
            _ => Self::Never,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Task {
    pub id: String,
    pub title: String,
    pub prompt: String,
    pub enabled: bool,
    pub schedule: Schedule,
    pub project: String,
    /// The one thread the runs go to; none for a task that starts a thread each time.
    pub thread: Option<String>,
    pub next_run: Option<Millis>,
    pub run: Run,
    pub error: Option<String>,
    /// Why the server will not run it, whatever the switch says.
    pub blocked: Option<String>,
    /// The task as the server said it, for the form that edits it.
    pub raw: Value,
}

impl Task {
    fn read(task: &Value) -> Option<Self> {
        let text = |key: &str| task[key].as_str().map(str::to_owned);
        let new_thread_each_time = task["threadMode"]
            .as_str()
            .is_some_and(|mode| mode == "new_thread");
        Some(Self {
            id: text("id")?,
            title: text("title")?,
            prompt: text("prompt")?,
            enabled: task["enabled"].as_bool()?,
            schedule: Schedule::read(&task["schedule"])?,
            project: text("projectId")?,
            thread: text("threadId").filter(|_| !new_thread_each_time),
            next_run: task["nextRunAt"].as_str().and_then(time::millis),
            run: Run::read(task),
            error: text("lastRunError")
                .filter(|error| !error.is_empty())
                .map(|error| own_words::said(&error).into_owned()),
            blocked: text("blockedByPolicy"),
            raw: task.clone(),
        })
    }

    /// What stands after the schedule: whether and when it runs next.
    #[must_use]
    pub fn next_label(&self, now: Millis) -> String {
        if let Some(blocked) = &self.blocked {
            return blocked.clone();
        }
        if !self.enabled {
            return "Paused".to_owned();
        }
        if self.schedule == Schedule::Webhook {
            return "Listening".to_owned();
        }
        match self.next_run {
            Some(then) => format!("Next run {}", relative(then, now)),
            None => "Not scheduled".to_owned(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct List {
    pub tasks: Vec<Task>,
    /// The server's IANA zone, which its times of day are in.
    pub zone: Option<String>,
}

impl List {
    /// One value of the stream. A task of a newer kind is left out, as the web app leaves it.
    #[must_use]
    pub fn read(value: &Value) -> Self {
        Self {
            tasks: (value["tasks"].as_array().into_iter().flatten())
                .filter_map(Task::read)
                .collect(),
            zone: value["timeZone"].as_str().map(str::to_owned),
        }
    }
}

/// `scheduledRelativeLabel`: `in 5m`, `in 3h`, `just now`, `2d ago`.
#[must_use]
pub fn relative(then: Millis, now: Millis) -> String {
    let ahead = then.saturating_sub(now);
    if ahead <= 0 {
        return match now.saturating_sub(then) {
            ..MINUTE => "just now".to_owned(),
            past @ MINUTE..HOUR => format!("{}m ago", past / MINUTE),
            past @ HOUR..DAY => format!("{}h ago", past / HOUR),
            past => format!("{}d ago", past / DAY),
        };
    }
    let minutes = (ahead + MINUTE - 1) / MINUTE;
    let hours = (minutes + 30) / 60;
    match () {
        () if minutes < 2 => "in under a minute".to_owned(),
        () if minutes < 60 => format!("in {minutes}m"),
        () if hours < 24 => format!("in {hours}h"),
        () => format!("in {}d", (hours + 12) / 24),
    }
}

/// How long until [`relative`] may read differently.
#[must_use]
pub fn relative_changes_in(then: Millis, now: Millis) -> Millis {
    let ahead = then.saturating_sub(now);
    if ahead > 0 {
        // The minutes are rounded up, so the label turns when a whole minute is left.
        return (ahead - 1) % MINUTE + 1;
    }
    time::age_changes_in(then, now)
}

const WEEKDAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];

/// `HH:MM` as `9:05 AM`; anything else as it is.
#[must_use]
pub fn time_of_day(text: &str) -> String {
    let parsed = text.split_once(':').and_then(|(hour, minute)| {
        let hour: u8 = hour.parse().ok().filter(|hour| *hour < 24)?;
        let minute: u8 = minute.parse().ok().filter(|minute| *minute < 60)?;
        Some((hour, minute))
    });
    let Some((hour, minute)) = parsed else {
        return text.to_owned();
    };
    if !crate::time::hour12() {
        return format!("{hour:02}:{minute:02}");
    }
    let half = if hour < 12 { "AM" } else { "PM" };
    format!("{}:{minute:02} {half}", (hour + 11) % 12 + 1)
}

/// The zone a time of day is meant in, as `en-US` shortly names it: `PDT` for the zones of the
/// United States and `GMT+2` for others. With no run to name it for, the United States are `PT`
/// and others have the offset of now (the web app says "Spain Time" there).
#[must_use]
pub fn zone_label(zone: &str, run: Option<Millis>, now: Millis) -> Option<String> {
    if matches!(zone, "Etc/UTC" | "UTC" | "GMT") {
        return Some("UTC".to_owned());
    }
    let found = TimeZone::get(zone).ok()?;
    let at = jiff::Timestamp::from_millisecond(run.unwrap_or(now)).ok()?;
    let info = found.to_offset_info(at);
    let short = info.abbreviation();
    let american = zone.starts_with("America/") || zone == "Pacific/Honolulu";
    let us = matches!(
        short,
        "EST" | "EDT" | "CST" | "CDT" | "MST" | "MDT" | "PST" | "PDT" | "AKST" | "AKDT" | "HST"
    );
    if american && us {
        let generic = match short {
            "EST" | "EDT" => "ET",
            "CST" | "CDT" => "CT",
            "PST" | "PDT" => "PT",
            "AKST" | "AKDT" => "AKT",
            "HST" => "HST",
            // Arizona keeps one time all year and is named by it.
            _ if zone == "America/Phoenix" => "MST",
            _ => "MT",
        };
        return Some(if run.is_some() { short } else { generic }.to_owned());
    }
    let seconds = info.offset().seconds();
    if seconds == 0 {
        return Some("GMT".to_owned());
    }
    let sign = if seconds < 0 { '-' } else { '+' };
    let minutes = seconds.unsigned_abs() / 60;
    let (hours, minutes) = (minutes / 60, minutes % 60);
    Some(if minutes == 0 {
        format!("GMT{sign}{hours}")
    } else {
        format!("GMT{sign}{hours}:{minutes:02}")
    })
}

/// `scheduleLabel`. A single run is written in the zone of this computer.
#[must_use]
pub fn schedule_label(task: &Task, zone: Option<&str>, now: Millis) -> String {
    schedule_label_here(task, zone, now, &TimeZone::system())
}

fn schedule_label_here(task: &Task, zone: Option<&str>, now: Millis, here: &TimeZone) -> String {
    match &task.schedule {
        Schedule::Webhook => "On webhook".to_owned(),
        Schedule::Once { run_at } => {
            let at = jiff::Timestamp::from_millisecond(*run_at).ok();
            let written = at.map(|at| {
                let at = at.to_zoned_datetime(here.clone());
                format!(
                    "{}, {}",
                    at.strftime("%b %-d, %Y"),
                    crate::time::of_day(&at)
                )
            });
            format!("Once, {}", written.unwrap_or_default())
        }
        Schedule::Interval { every_ms } => {
            let every = *every_ms;
            if every >= HOUR && every % HOUR == 0 {
                match every / HOUR {
                    1 => "Every hour".to_owned(),
                    hours => format!("Every {hours} hours"),
                }
            } else if every % MINUTE == 0 {
                format!("Every {} min", every / MINUTE)
            } else {
                format!("Every {} sec", (every + 500) / 1000)
            }
        }
        Schedule::FixedTime {
            time_of_day: at,
            weekdays,
        } => {
            let days = match weekdays.as_slice() {
                [] | [0, 1, 2, 3, 4, 5, 6] => "Daily".to_owned(),
                [1, 2, 3, 4, 5] => "Weekdays".to_owned(),
                days => (days.iter())
                    .filter_map(|day| WEEKDAYS.get(usize::from(*day)))
                    .copied()
                    .collect::<Vec<_>>()
                    .join(", "),
            };
            let mut label = format!("{days} at {}", time_of_day(at));
            if let Some(zone) = zone.and_then(|zone| zone_label(zone, task.next_run, now)) {
                label.push(' ');
                label.push_str(&zone);
            }
            label
        }
    }
}

#[must_use]
pub fn set_enabled(id: &str, enabled: bool) -> Value {
    json!({"id": id, "enabled": enabled})
}

/// The payload of [`RUN_NOW`] and [`DELETE`].
#[must_use]
pub fn task(id: &str) -> Value {
    json!({"id": id})
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(text: &str) -> Millis {
        time::millis(text).unwrap()
    }

    fn read(schedule: Value) -> Task {
        let task = json!({"id": "t", "title": "Tidy", "prompt": "Tidy up", "enabled": true,
            "schedule": schedule, "projectId": "p", "threadId": null, "nextRunAt": null,
            "lastRunStatus": "never", "lastRunError": null});
        List::read(&json!({"tasks": [task]})).tasks.remove(0)
    }

    #[test]
    fn a_schedule_is_written_as_in_the_web_app() {
        let now = at("2026-07-15T12:00:00Z");
        let label = |schedule| schedule_label_here(&read(schedule), None, now, &TimeZone::UTC);
        let every = |ms: i64| label(json!({"type": "interval", "everyMs": ms}));
        assert_eq!(
            [3_600_000, 7_200_000, 900_000, 5_400_000, 90_000].map(every),
            [
                "Every hour",
                "Every 2 hours",
                "Every 15 min",
                "Every 90 min",
                "Every 90 sec"
            ]
        );
        let fixed = |days: Value| {
            label(json!({"type": "fixed_time", "timeOfDay": "9:05", "weekdays": days}))
        };
        assert_eq!(fixed(json!(null)), "Daily at 9:05 AM");
        assert_eq!(fixed(json!([1, 2, 3, 4, 5])), "Weekdays at 9:05 AM");
        assert_eq!(fixed(json!([6, 1, 1])), "Mon, Sat at 9:05 AM");
        assert_eq!(
            label(json!({"type": "once", "runAt": "2026-12-23T09:00:00.000Z"})),
            "Once, Dec 23, 2026, 9:00 AM"
        );
        assert_eq!(label(json!({"type": "webhook"})), "On webhook");
        assert_eq!(
            ["0:05", "12:00", "23:59", "soon"].map(time_of_day),
            ["12:05 AM", "12:00 PM", "11:59 PM", "soon"]
        );
    }

    /// What Node's `Intl` says for `en-US`, with `short` where there is a run and `shortGeneric`
    /// where there is none.
    #[test]
    fn a_zone_is_named_shortly() {
        let winter = Some(at("2026-01-15T12:00:00Z"));
        let summer = Some(at("2026-07-15T12:00:00Z"));
        for (zone, january, july) in [
            ("Europe/Madrid", "GMT+1", "GMT+2"),
            ("Europe/London", "GMT", "GMT+1"),
            ("America/Los_Angeles", "PST", "PDT"),
            ("America/New_York", "EST", "EDT"),
            ("America/Phoenix", "MST", "MST"),
            ("Pacific/Honolulu", "HST", "HST"),
            ("Asia/Kolkata", "GMT+5:30", "GMT+5:30"),
            ("America/Sao_Paulo", "GMT-3", "GMT-3"),
            ("Australia/Sydney", "GMT+11", "GMT+10"),
            ("Etc/UTC", "UTC", "UTC"),
        ] {
            let said = [winter, summer].map(|run| zone_label(zone, run, 0).unwrap());
            assert_eq!(said, [january, july], "{zone}");
        }
        let generic = |zone| zone_label(zone, None, at("2026-07-15T12:00:00Z")).unwrap();
        assert_eq!(
            [
                "America/Los_Angeles",
                "America/Toronto",
                "America/Denver",
                "America/Phoenix"
            ]
            .map(generic),
            ["PT", "ET", "MT", "MST"]
        );
        assert_eq!(zone_label("Nowhere/Here", None, 0), None);
    }

    #[test]
    fn the_next_run_is_said_from_now() {
        let now = at("2026-12-22T12:00:00Z");
        let said = |seconds: i64| relative(now + seconds * 1000, now);
        assert_eq!(
            [30, 61, 59 * 60, 90 * 60, 23 * 3600, 36 * 3600].map(said),
            [
                "in under a minute",
                "in 2m",
                "in 59m",
                "in 2h",
                "in 23h",
                "in 2d"
            ]
        );
        assert_eq!(
            [0, -90, -7200, -200_000].map(said),
            ["just now", "1m ago", "2h ago", "2d ago"]
        );
        assert_eq!(relative_changes_in(now + 90_000, now), 30_000);
        assert_eq!(relative_changes_in(now + 120_000, now), 60_000);

        let mut task = read(json!({"type": "interval", "everyMs": 900_000}));
        assert_eq!(task.next_label(now), "Not scheduled");
        task.next_run = Some(now + 300_000);
        assert_eq!(task.next_label(now), "Next run in 5m");
        task.enabled = false;
        assert_eq!(task.next_label(now), "Paused");
        task.blocked = Some("Webhooks are off.".to_owned());
        assert_eq!(task.next_label(now), "Webhooks are off.");
    }

    #[test]
    fn a_task_of_a_newer_kind_is_left_out_and_a_run_says_how_it_went() {
        let base = |status: &str, queued: bool, going: bool| {
            Run::read(&json!({"lastRunStatus": status, "lastRunQueued": queued,
                "lastRunInProgress": going}))
        };
        assert_eq!(base("succeeded", true, false), Run::Queued);
        assert_eq!(base("succeeded", false, true), Run::Running);
        assert_eq!(base("succeeded", false, false), Run::Succeeded);
        assert_eq!(base("failed", true, true), Run::Failed);
        assert_eq!(base("never", false, false), Run::Never);

        let list = List::read(&json!({"timeZone": "Europe/Madrid", "tasks": [
            {"id": "new", "title": "?", "prompt": "?", "enabled": true, "projectId": "p",
             "schedule": {"type": "on_the_moon"}},
            {"id": "old", "title": "Tidy", "prompt": "Tidy up", "enabled": false,
             "projectId": "p", "threadId": "th", "threadMode": "continue",
             "schedule": {"type": "webhook"}},
        ]}));
        assert_eq!(list.tasks.len(), 1);
        assert_eq!(list.tasks[0].thread.as_deref(), Some("th"));
        assert_eq!(list.zone.as_deref(), Some("Europe/Madrid"));
    }
}
