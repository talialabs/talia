//! Snoozing a thread: what holds it, the times the menu offers, and what a row says of when it wakes
//! (the web app's `threadSettled.ts`). Times of the menu are of the user's own calendar.

use jiff::tz::TimeZone;
use jiff::{Span, Timestamp, ZonedDateTime};
use serde_json::{Value, json};

use crate::alerts::Facts;
use crate::time::{Millis, millis, optional};
use crate::wire::Thread;

/// A wake so far out that it never comes.
pub const INDEFINITE: &str = "9999-12-31T23:59:59.000Z";

/// A message that no run has taken up keeps a thread from being snoozed for this long.
const QUEUED_GRACE: Millis = 2 * 60_000;

const MINUTE: Millis = 60_000;

/// Until when the thread is snoozed, as the server writes it, unless it has asked for the user since
/// (`effectiveSnoozed` without the clock: whether that time has come is the caller's to see). The
/// rule of that asking is the alerts'.
#[must_use]
pub fn holds<'a>(thread: &'a Thread, facts: &Facts) -> Option<(Millis, &'a str)> {
    let written = thread.snoozed_until.as_deref()?;
    let until = millis(written)?;
    (!facts.raised_hand()).then_some((until, written))
}

/// Whether something of the thread waits on the user or is about to run (`canSnooze`), apart from
/// a message that was just sent.
#[must_use]
pub fn may_be_snoozed(thread: &Thread) -> bool {
    let request = thread.pending_runtime_request.as_ref();
    request.is_none_or(|request| request.kind == "user_input")
        && thread.pending_guest_message_count == 0
        && !matches!(thread.status.as_str(), "preparing" | "queued" | "starting")
}

/// When a message was written that no run has taken up yet.
#[must_use]
pub fn unadopted(thread: &Thread) -> Option<Millis> {
    let wrote = optional(thread.latest_user_message_at.as_ref())?;
    let runs = [
        &thread.latest_run_requested_at,
        &thread.latest_run_started_at,
        &thread.latest_run_completed_at,
    ];
    let older = |at: &Option<String>| optional(at.as_ref()).is_none_or(|at| at < wrote);
    (thread.status != "failed" && runs.into_iter().all(older)).then_some(wrote)
}

/// Whether such a message is still new enough to wait for.
#[must_use]
pub fn waits_for_a_run(unadopted: Option<Millis>, now: Millis) -> bool {
    unadopted.is_some_and(|wrote| (now - wrote).abs() <= QUEUED_GRACE)
}

/// One time the menu offers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Preset {
    pub label: String,
    /// The time it wakes, in the user's words; empty for never.
    pub when: String,
    wake: Wake,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Wake {
    At(Millis),
    /// This long from the moment it is picked, shown as if picked when the menu opened.
    After {
        length: Millis,
        shown: Millis,
    },
    Never,
}

impl Preset {
    /// A moment of the user's own choosing.
    #[must_use]
    pub fn at(at: Millis) -> Self {
        Self {
            label: "Custom…".to_owned(),
            when: String::new(),
            wake: Wake::At(at),
        }
    }

    /// What to send if it is picked at `now`; none if its time has passed since the menu opened.
    #[must_use]
    pub fn until(&self, now: Millis) -> Option<String> {
        match self.wake {
            Wake::At(at) => (at > now).then(|| written(at)),
            Wake::After { length, .. } => Some(written(now + length)),
            Wake::Never => Some(INDEFINITE.to_owned()),
        }
    }
}

/// The most one field of "Custom snooze" counts.
const MOST: f64 = 1e9;

/// What a step of one of those fields writes into it; none for a step that cannot be made: below
/// none, or above the most a field counts.
#[must_use]
pub fn stepped(typed: &str, by: i32) -> Option<String> {
    let typed = typed.trim().replace(',', ".");
    let count = match typed.is_empty() {
        true => Some(0.0),
        false => typed.parse::<f64>().ok().filter(|count| count.is_finite()),
    };
    if count.is_some_and(|count| (by < 0 && count <= 0.0) || (by > 0 && count >= MOST)) {
        return None;
    }
    let next = count.unwrap_or(0.0).floor() + f64::from(by);
    Some(format!("{}", next.clamp(0.0, MOST)))
}

/// The length typed in the three fields of "Custom snooze"; none for nothing, or for what is no
/// number. A field left empty counts as none of it.
#[must_use]
pub fn typed_length(days: &str, hours: &str, minutes: &str) -> Option<Millis> {
    let count = |typed: &str| -> Option<i64> {
        let typed = typed.trim();
        if typed.is_empty() {
            return Some(0);
        }
        // A part of one is dropped, and less than none is none.
        let typed: f64 = typed.replace(',', ".").parse().ok()?;
        #[expect(clippy::cast_possible_truncation, reason = "cut to a range that fits")]
        let whole = typed.is_finite().then(|| typed.clamp(0.0, MOST) as i64);
        whole
    };
    let total = count(days)? * 24 * 60 + count(hours)? * 60 + count(minutes)?;
    (total > 0).then(|| total * MINUTE)
}

/// The moment a day and a time typed in "Custom snooze" say, in the user's zone; none for one that
/// is not ahead of `now`, or that the clocks skip (`resolveCustomSnooze`).
#[must_use]
pub fn typed_moment(date: &str, time: &str, now: Millis) -> Option<Millis> {
    typed_moment_in(date, time, now, &TimeZone::system())
}

fn typed_moment_in(date: &str, time: &str, now: Millis, zone: &TimeZone) -> Option<Millis> {
    let date: jiff::civil::Date = date.trim().parse().ok()?;
    let (hour, minute) = time.trim().split_once(':')?;
    let time = jiff::civil::Time::new(hour.parse().ok()?, minute.parse().ok()?, 0, 0).ok()?;
    let asked = date.to_datetime(time);
    let ambiguous = zone.to_ambiguous_zoned_datetime(asked);
    let first = ambiguous.clone().compatible().ok()?;
    if first.datetime() != asked {
        return None;
    }
    let mut at = first.timestamp().as_millisecond();
    // An hour that comes twice: once the first has passed, the second.
    if at <= now {
        at = ambiguous.later().ok()?.timestamp().as_millisecond();
    }
    (at > now).then_some(at)
}

/// A day of the calendar: the year, the month and the day of it.
pub type Day = (i32, u8, u8);

/// What "Custom snooze" holds when it opens, an hour from `now`: the day, and the hour and minute.
#[must_use]
pub fn typed_start(now: Millis) -> Option<(Day, (u8, u8))> {
    let at = local(now.saturating_add(60 * MINUTE))?;
    let small = |part: i8| u8::try_from(part).ok();
    Some((
        (i32::from(at.year()), small(at.month())?, small(at.day())?),
        (small(at.hour())?, small(at.minute())?),
    ))
}

/// The day of `now`, before which "Custom snooze" offers none.
#[must_use]
pub fn today(now: Millis) -> Option<Day> {
    let at = local(now)?;
    let small = |part: i8| u8::try_from(part).ok();
    Some((i32::from(at.year()), small(at.month())?, small(at.day())?))
}

/// "Dec 24, 2026".
#[must_use]
pub fn day_words((year, month, day): Day) -> String {
    let date = i16::try_from(year).ok().zip(i8::try_from(month).ok());
    let date = date.zip(i8::try_from(day).ok());
    let date = date.and_then(|((year, month), day)| jiff::civil::Date::new(year, month, day).ok());
    date.map_or_else(String::new, |date| date.strftime("%b %-d, %Y").to_string())
}

fn local(at: Millis) -> Option<ZonedDateTime> {
    let at = Timestamp::from_millisecond(at).ok()?;
    Some(at.to_zoned_datetime(TimeZone::system()))
}

/// "Returns today at 6:12 PM", "… tomorrow at 9:00 AM", or "… on Mon, Sep 29 at 9:00 AM".
#[must_use]
pub fn returns(at: Millis, now: Millis) -> String {
    returns_in(at, now, &TimeZone::system())
}

fn returns_in(at: Millis, now: Millis, zone: &TimeZone) -> String {
    let (Ok(at), Ok(now)) = (
        Timestamp::from_millisecond(at),
        Timestamp::from_millisecond(now),
    ) else {
        return String::new();
    };
    let wake = at.to_zoned_datetime(zone.clone());
    let today = now.to_zoned_datetime(zone.clone()).date();
    let time = crate::time::of_day(&wake);
    if wake.date() == today {
        format!("Returns today at {time}")
    } else if today.tomorrow().is_ok_and(|next| wake.date() == next) {
        format!("Returns tomorrow at {time}")
    } else if wake.year() == today.year() {
        format!("Returns on {} at {time}", wake.strftime("%a, %b %-d"))
    } else {
        format!("Returns on {} at {time}", wake.strftime("%a, %b %-d, %Y"))
    }
}

pub(crate) fn written(at: Millis) -> String {
    let at = Timestamp::from_millisecond(at).unwrap_or_default();
    at.strftime("%Y-%m-%dT%H:%M:%S%.3fZ").to_string()
}

/// The menu at `now`: the server's presets, or the web app's, soonest first and one for each minute,
/// and "Indefinitely" (`resolveSnoozePresets`). `config` is the answer of `server.getConfig`.
#[must_use]
pub fn presets(config: &Value, now: Millis) -> Vec<Preset> {
    presets_in(config, now, &TimeZone::system())
}

fn presets_in(config: &Value, now: Millis, zone: &TimeZone) -> Vec<Preset> {
    let built_in;
    let settings = if let Some(own) = config["settings"]["snoozePresets"].as_array() {
        own
    } else {
        built_in = [
            json!({"kind": "after", "minutes": 60}),
            json!({"kind": "after", "minutes": 180}),
            json!({"kind": "at", "day": "today", "time": "18:00"}),
            json!({"kind": "at", "day": "tomorrow", "time": "09:00"}),
            json!({"kind": "at", "day": "monday", "time": "09:00"}),
        ]
        .to_vec();
        &built_in
    };
    let Ok(today) = Timestamp::from_millisecond(now) else {
        return Vec::new();
    };
    let today = today.to_zoned_datetime(zone.clone());
    let mut all: Vec<(Millis, Preset)> = { settings.iter() }
        .filter_map(|setting| preset(setting, now, &today))
        .collect();
    // By the minute, so that a length and a set time in one minute are one; the first of the
    // settings stays.
    all.sort_by_key(|(at, _)| at / MINUTE);
    all.dedup_by_key(|(at, _)| *at / MINUTE);
    let mut all: Vec<Preset> = all.into_iter().map(|(_, preset)| preset).collect();
    all.push(Preset {
        label: "Indefinitely".to_owned(),
        when: String::new(),
        wake: Wake::Never,
    });
    all
}

/// What one choice of the setting makes of the menu at `now`: when it wakes, its words and its
/// time. None for one whose time of today has passed.
pub(crate) fn preview(
    setting: &Value,
    now: Millis,
    zone: &TimeZone,
) -> Option<(Millis, String, String)> {
    let today = Timestamp::from_millisecond(now).ok()?;
    let (at, preset) = preset(setting, now, &today.to_zoned_datetime(zone.clone()))?;
    Some((at, preset.label, preset.when))
}

/// The words and times of the menu at `now`.
pub(crate) fn lines(config: &Value, now: Millis, zone: &TimeZone) -> Vec<(String, String)> {
    let all = presets_in(config, now, zone).into_iter();
    all.map(|one| (one.label, one.when)).collect()
}

fn preset(setting: &Value, now: Millis, today: &ZonedDateTime) -> Option<(Millis, Preset)> {
    // Whether the label says which day it is.
    let (at, label, names_the_day, wake) = match setting["kind"].as_str()? {
        "after" => {
            let minutes = setting["minutes"].as_i64().filter(|minutes| *minutes > 0)?;
            let length = minutes.checked_mul(MINUTE)?;
            let at = now.checked_add(length)?;
            let wake = Wake::After { length, shown: at };
            (at, lasting(minutes), false, wake)
        }
        "at" => {
            let day = setting["day"].as_str()?;
            let (hour, minute) = setting["time"].as_str()?.split_once(':')?;
            let (hour, minute) = (hour.parse().ok()?, minute.parse().ok()?);
            let ahead = days_ahead(day, today)?;
            let date = today.date().checked_add(Span::new().days(ahead)).ok()?;
            let time = jiff::civil::Time::new(hour, minute, 0, 0).ok()?;
            let ambiguous = today
                .time_zone()
                .to_ambiguous_zoned_datetime(date.to_datetime(time));
            let mut wake = ambiguous.clone().compatible().ok()?;
            // An hour that comes twice: once the first has passed, the second.
            if wake <= *today {
                wake = ambiguous.later().ok()?;
            }
            // A time of today that has passed is left out.
            if wake <= *today {
                return None;
            }
            let label = named(day, ahead, hour)?;
            let at = wake.timestamp().as_millisecond();
            (at, label, !(ahead > 1 && day == "monday"), Wake::At(at))
        }
        _ => return None,
    };
    let woken = Timestamp::from_millisecond(at).ok()?;
    let woken = woken.to_zoned_datetime(today.time_zone().clone());
    let when = said(&woken, today, names_the_day);
    Some((at, Preset { label, when, wake }))
}

/// `3:04 PM`, with the day in front when neither the label nor today says it.
fn said(wake: &ZonedDateTime, today: &ZonedDateTime, names_the_day: bool) -> String {
    let time = crate::time::of_day(wake);
    if names_the_day || wake.date() == today.date() {
        return time;
    }
    // A weekday alone would not say which week.
    let week_out = today.date().checked_add(Span::new().days(7));
    let day = if week_out.is_ok_and(|week_out| wake.date() < week_out) {
        wake.strftime("%a")
    } else if wake.year() == today.year() {
        wake.strftime("%b %-d")
    } else {
        wake.strftime("%b %-d, %Y")
    };
    format!("{day} {time}")
}

/// "In 3 hours", "In 90 minutes", "In 2 days": the largest unit that divides evenly.
fn lasting(minutes: i64) -> String {
    let (count, unit) = if minutes % (24 * 60) == 0 {
        (minutes / (24 * 60), "day")
    } else if minutes % 60 == 0 {
        (minutes / 60, "hour")
    } else {
        (minutes, "minute")
    };
    let more = if count == 1 { "" } else { "s" };
    format!("In {count} {unit}{more}")
}

const WEEKDAYS: [(&str, &str); 7] = [
    ("sunday", "Sunday"),
    ("monday", "Monday"),
    ("tuesday", "Tuesday"),
    ("wednesday", "Wednesday"),
    ("thursday", "Thursday"),
    ("friday", "Friday"),
    ("saturday", "Saturday"),
];

/// Days until `day`: a weekday is its next one after today.
fn days_ahead(day: &str, today: &ZonedDateTime) -> Option<i64> {
    match day {
        "today" => Some(0),
        "tomorrow" => Some(1),
        _ => {
            let index = WEEKDAYS.iter().position(|(one, _)| *one == day)?;
            let index = i64::try_from(index).ok()?;
            let now = i64::from(today.weekday().to_sunday_zero_offset());
            Some(match (index - now).rem_euclid(7) {
                0 => 7,
                ahead => ahead,
            })
        }
    }
}

/// The words of a set time follow how far off it is, so that a Monday on a Sunday is "Tomorrow".
fn named(day: &str, ahead: i64, hour: i8) -> Option<String> {
    let words = match ahead {
        0 if hour < 12 => "This morning",
        0 if hour < 17 => "This afternoon",
        0 => "This evening",
        1 => "Tomorrow",
        _ if day == "monday" => "Next week",
        _ => {
            let (_, name) = WEEKDAYS.iter().find(|(one, _)| *one == day)?;
            let next = if ahead == 7 { "Next " } else { "" };
            return Some(format!("{next}{name}"));
        }
    };
    Some(words.to_owned())
}

/// What the corner of a snoozed row says (`snoozeWakeLabel`): `∞`, `now`, `5m`, `3h`, `2d`.
#[must_use]
pub fn wake_label(until: Millis, now: Millis) -> String {
    if millis(INDEFINITE).is_some_and(|never| until >= never) {
        return "∞".to_owned();
    }
    if until <= now {
        return "now".to_owned();
    }
    // Clock minutes: a length keeps the seconds it was picked in.
    let minutes = (until / MINUTE - now / MINUTE).max(1);
    let up = |unit: i64| (minutes + unit - 1) / unit;
    match minutes {
        ..60 => format!("{minutes}m"),
        60..1440 => format!("{}h", up(60)),
        _ => format!("{}d", up(1440)),
    }
}

/// How long until [`wake_label`] says something else, or the thread wakes.
#[must_use]
pub fn wake_label_changes_in(until: Millis, now: Millis) -> Millis {
    (MINUTE - now.rem_euclid(MINUTE)).min(until - now).max(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(written: &str) -> Millis {
        millis(written).expect("a time")
    }

    fn menu(config: &Value, now: &str) -> Vec<(String, String, Option<String>)> {
        let now = at(now);
        let all = presets_in(config, now, &TimeZone::UTC).into_iter();
        all.map(|one| (one.label.clone(), one.when.clone(), one.until(now)))
            .collect()
    }

    fn row(label: &str, when: &str, until: &str) -> (String, String, Option<String>) {
        (label.into(), when.into(), Some(until.into()))
    }

    #[test]
    fn a_step_stops_at_none_and_at_the_most() {
        for (typed, by) in [
            ("0", -1),
            ("", -1),
            ("-3", -1),
            ("1000000000", 1),
            ("2e9", 1),
        ] {
            assert_eq!(stepped(typed, by), None, "{typed} {by}");
        }
        assert_eq!(stepped("", 1).as_deref(), Some("1"));
        assert_eq!(stepped("0,5", -1).as_deref(), Some("0"));
        assert_eq!(stepped("999999999.5", 1).as_deref(), Some("1000000000"));
        assert_eq!(stepped("soon", -1).as_deref(), Some("0"));
    }

    #[test]
    fn a_typed_length_is_the_sum_of_its_fields() {
        assert_eq!(typed_length("", "2", ""), Some(120 * MINUTE));
        assert_eq!(typed_length("1", "1", "1"), Some((24 * 60 + 61) * MINUTE));
        assert_eq!(typed_length("0", "1,9", "-5"), Some(60 * MINUTE));
        for (days, hours, minutes) in [("", "", ""), ("0", "0", "0"), ("two", "1", "")] {
            assert_eq!(typed_length(days, hours, minutes), None);
        }
    }

    #[test]
    fn a_typed_moment_is_ahead_and_on_the_clock() {
        let zone = TimeZone::get("Europe/Madrid").expect("the zone");
        let now = at("2027-03-27T10:00:00.000Z");
        let typed = |date, time| typed_moment_in(date, time, now, &zone).map(written);
        assert_eq!(
            typed("2027-03-27", "12:00").as_deref(),
            Some("2027-03-27T11:00:00.000Z")
        );
        // Passed, and no such time: the clocks go from 2:00 to 3:00.
        assert_eq!(typed("2027-03-27", "11:00"), None);
        assert_eq!(typed("2027-03-28", "02:30"), None);
        assert_eq!(typed("2027-02-30", "12:00"), None);
        assert_eq!(typed("", "12:00"), None);
        // 2:30 comes twice on the last Sunday of October.
        let between = at("2027-10-31T00:45:00.000Z");
        assert_eq!(
            typed_moment_in("2027-10-31", "02:30", between, &zone).map(written),
            Some("2027-10-31T01:30:00.000Z".to_owned())
        );
    }

    #[test]
    fn the_return_of_a_thread_is_said_by_how_far_off_it_is() {
        let now = at("2026-12-23T10:00:00.000Z");
        let said = |when| returns_in(at(when), now, &TimeZone::UTC);
        assert_eq!(said("2026-12-23T18:12:00.000Z"), "Returns today at 6:12 PM");
        assert_eq!(
            said("2026-12-24T09:00:00.000Z"),
            "Returns tomorrow at 9:00 AM"
        );
        assert_eq!(
            said("2026-12-28T09:00:00.000Z"),
            "Returns on Mon, Dec 28 at 9:00 AM"
        );
        assert_eq!(
            said("2027-01-04T09:00:00.000Z"),
            "Returns on Mon, Jan 4, 2027 at 9:00 AM"
        );
    }

    #[test]
    fn the_menu_offers_the_web_apps_times_soonest_first() {
        // A Tuesday.
        assert_eq!(
            menu(&json!({}), "2026-12-22T10:00:30.000Z"),
            [
                row("In 1 hour", "11:00 AM", "2026-12-22T11:00:30.000Z"),
                row("In 3 hours", "1:00 PM", "2026-12-22T13:00:30.000Z"),
                row("This evening", "6:00 PM", "2026-12-22T18:00:00.000Z"),
                row("Tomorrow", "9:00 AM", "2026-12-23T09:00:00.000Z"),
                row("Next week", "Mon 9:00 AM", "2026-12-28T09:00:00.000Z"),
                row("Indefinitely", "", INDEFINITE),
            ]
        );
        // This evening has passed, a length runs into tomorrow, and Monday is tomorrow.
        assert_eq!(
            menu(&json!({}), "2026-12-27T23:30:00.000Z"),
            [
                row("In 1 hour", "Mon 12:30 AM", "2026-12-28T00:30:00.000Z"),
                row("In 3 hours", "Mon 2:30 AM", "2026-12-28T02:30:00.000Z"),
                row("Tomorrow", "9:00 AM", "2026-12-28T09:00:00.000Z"),
                row("Indefinitely", "", INDEFINITE),
            ]
        );
    }

    #[test]
    fn the_servers_own_times_are_offered_instead() {
        let config = json!({"settings": {"snoozePresets": [
            {"kind": "after", "minutes": 90},
            {"kind": "at", "day": "tuesday", "time": "08:15"},
            {"kind": "after", "minutes": 2880},
            {"kind": "at", "day": "today", "time": "11:30"},
        ]}});
        assert_eq!(
            menu(&config, "2026-12-22T10:00:00.000Z"),
            [
                // The length and the set time in one minute: the first of the settings.
                row("In 90 minutes", "11:30 AM", "2026-12-22T11:30:00.000Z"),
                row("In 2 days", "Thu 10:00 AM", "2026-12-24T10:00:00.000Z"),
                row("Next Tuesday", "8:15 AM", "2026-12-29T08:15:00.000Z"),
                row("Indefinitely", "", INDEFINITE),
            ]
        );
    }

    #[test]
    fn a_length_starts_when_it_is_picked_and_a_passed_time_is_gone() {
        let opened = at("2026-12-22T17:59:00.000Z");
        let all = presets_in(&json!({}), opened, &TimeZone::UTC);
        let later = at("2026-12-22T18:01:00.000Z");
        assert_eq!(all[0].label, "This evening");
        assert_eq!(all[0].until(later), None);
        assert_eq!(
            all[1].until(later).as_deref(),
            Some("2026-12-22T19:01:00.000Z")
        );
    }

    #[test]
    fn a_row_says_how_long_it_sleeps() {
        let now = at("2026-12-22T10:00:50.000Z");
        let said = |until: &str| wake_label(at(until), now);
        assert_eq!(said("2026-12-22T10:00:00.000Z"), "now");
        assert_eq!(said("2026-12-22T10:00:55.000Z"), "1m");
        assert_eq!(said("2026-12-22T10:59:00.000Z"), "59m");
        assert_eq!(said("2026-12-22T11:01:00.000Z"), "2h");
        assert_eq!(said("2026-12-24T10:00:00.000Z"), "2d");
        assert_eq!(said(INDEFINITE), "∞");
        assert_eq!(wake_label_changes_in(now + 3 * MINUTE, now), 10_000);
        assert_eq!(wake_label_changes_in(now + 4_000, now), 4_000);
    }

    fn thread(fields: Value) -> Thread {
        let mut value = json!({"id": "t", "status": "idle",
            "snoozedUntil": "2026-12-23T09:00:00.000Z", "snoozedAt": "2026-12-22T10:00:00.000Z",
            "updatedAt": "2026-12-22T10:00:00.000Z"});
        for (key, one) in fields.as_object().expect("fields") {
            value[key] = one.clone();
        }
        serde_json::from_value(value).expect("a thread")
    }

    #[test]
    fn only_a_request_or_a_fresh_failure_ends_a_snooze_early() {
        let held = |fields: Value| {
            let thread = thread(fields);
            holds(&thread, &Facts::of(&thread)).is_some()
        };
        let asked = |kind: &str, at: &str| json!({"pendingRuntimeRequest": {"kind": kind, "createdAt": at}});
        assert!(held(json!({})));
        assert!(held(json!({"status": "running"})));
        assert!(held(json!({"snoozedUntil": INDEFINITE})));
        assert!(!held(asked("command", "2026-12-22T09:00:00.000Z")));
        assert!(
            held(asked("user_input", "2026-12-22T09:00:00.000Z")),
            "asked before"
        );
        assert!(!held(asked("user_input", "2026-12-22T11:00:00.000Z")));
        assert!(!held(json!({"pendingGuestMessageCount": 1})));
        let failed =
            |at: &str| json!({"status": "failed", "latestRunId": "r", "latestRunCompletedAt": at});
        assert!(held(failed("2026-12-22T09:00:00.000Z")));
        assert!(!held(failed("2026-12-22T11:00:00.000Z")));
        // As a question of its own: work in the background that waits for the user.
        let waits = |at: &str| json!({"pendingBackgroundTasks": [{"needsUserAction": true, "needsUserActionAt": at}]});
        assert!(held(waits("2026-12-22T09:00:00.000Z")));
        assert!(!held(waits("2026-12-22T11:00:00.000Z")));
        assert!(!held(json!({"snoozedUntil": null})));
    }

    #[test]
    fn a_message_no_run_has_taken_up_waits_two_minutes() {
        let wrote = at("2026-12-22T10:00:00.000Z");
        let sent = json!({"latestUserMessageAt": "2026-12-22T10:00:00.000Z"});
        assert_eq!(unadopted(&thread(sent.clone())), Some(wrote));
        let mut taken = sent;
        taken["latestRunRequestedAt"] = "2026-12-22T10:00:00.000Z".into();
        assert_eq!(unadopted(&thread(taken)), None);
        assert!(waits_for_a_run(Some(wrote), wrote + QUEUED_GRACE));
        assert!(!waits_for_a_run(Some(wrote), wrote + QUEUED_GRACE + 1));
        assert!(!may_be_snoozed(&thread(json!({"status": "starting"}))));
        assert!(may_be_snoozed(&thread(json!({"status": "running"}))));
    }
}
