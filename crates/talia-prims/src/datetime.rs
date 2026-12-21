//! Instants as upstream holds and stores them (`DateTime.Utc`), and the zoned
//! arithmetic of its schedules.

use std::fmt;

use jiff::tz::TimeZone;
use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::date_parse;
use crate::js::{is_js_whitespace, trim_end};

/// The furthest instant a JavaScript `Date` holds, in milliseconds.
const MAX_MILLIS: i64 = 8_640_000_000_000_000;
const DAY_MILLIS: i64 = 86_400_000;

/// Days from 1970-01-01 to a date of the proleptic Gregorian calendar. The
/// month is from 1 to 12; the day may run over.
const fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let year_of_era = year - era * 400;
    let month_from_march = (month + 9) % 12;
    let day_of_year = (153 * month_from_march + 2) / 5;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468 + day - 1
}

/// Year, month (from 1) and day.
const fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let days = days + 719_468;
    let era = days.div_euclid(146_097);
    let day_of_era = days - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_from_march = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_from_march + 2) / 5 + 1;
    let month = (month_from_march + 2) % 12 + 1;
    let year = year_of_era + era * 400 + if month <= 2 { 1 } else { 0 };
    (year, month, day)
}

/// The calendar fields of an instant in some zone (`DateTime.toParts`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Parts {
    pub year: i64,
    /// From 1.
    pub month: i64,
    pub day: i64,
    pub hour: i64,
    pub minute: i64,
    pub second: i64,
    pub millisecond: i64,
    /// Sunday is 0. Ignored by [`Zone::resolve`].
    pub week_day: i64,
}

impl Parts {
    fn of_millis(millis: i64) -> Self {
        let days = millis.div_euclid(DAY_MILLIS);
        let rest = millis.rem_euclid(DAY_MILLIS);
        let (year, month, day) = civil_from_days(days);
        Self {
            year,
            month,
            day,
            hour: rest / 3_600_000,
            minute: rest / 60_000 % 60,
            second: rest / 1000 % 60,
            millisecond: rest % 1000,
            // 1970-01-01 was a Thursday.
            week_day: (days + 4).rem_euclid(7),
        }
    }

    /// `Date.UTC` of the fields, each of which may run over into the next
    /// larger one (as `setUTCDate` and `setUTCHours` allow).
    fn to_millis(self) -> i64 {
        let months = self.year * 12 + self.month - 1;
        let days = days_from_civil(months.div_euclid(12), months.rem_euclid(12) + 1, self.day);
        days * DAY_MILLIS
            + self.hour * 3_600_000
            + self.minute * 60_000
            + self.second * 1000
            + self.millisecond
    }
}

/// How a wall-clock time that happens twice, or not at all, is placed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Disambiguation {
    #[default]
    Compatible,
    Earlier,
    Later,
}

/// A named time zone (`DateTime.TimeZone.Named`).
#[derive(Debug, Clone)]
pub struct Zone {
    id: String,
    zone: TimeZone,
}

impl Zone {
    #[must_use]
    pub fn utc() -> Self {
        Self {
            id: "UTC".to_owned(),
            zone: TimeZone::UTC,
        }
    }

    /// `DateTime.zoneMakeNamed`: `None` for a name that is no zone.
    #[must_use]
    pub fn named(name: &str) -> Option<Self> {
        let zone = TimeZone::get(name).ok()?;
        let id = zone.iana_name().unwrap_or(name).to_owned();
        Some(Self { id, zone })
    }

    /// The machine's zone. Take it once, where the program starts, and pass it
    /// on.
    #[must_use]
    pub fn system() -> Self {
        let zone = TimeZone::system();
        let id = zone.iana_name().unwrap_or("UTC").to_owned();
        Self { id, zone }
    }

    /// The IANA name (`DateTime.zoneToString`).
    #[must_use]
    pub fn id(&self) -> &str {
        &self.id
    }

    /// The offset from UTC at an instant, in milliseconds.
    fn offset_millis(&self, millis: i64) -> i64 {
        // jiff stops at the year 9999; the calendar, and with it the rules for
        // daylight saving, repeats every 400 years (146,097 days).
        const CYCLE: i64 = 146_097 * DAY_MILLIS;
        const YEAR_9600: i64 = 240_784_704_000_000;
        let millis = if millis > YEAR_9600 {
            YEAR_9600 - CYCLE + (millis - YEAR_9600) % CYCLE
        } else {
            millis
        };
        let clamped = millis.max(jiff::Timestamp::MIN.as_millisecond());
        jiff::Timestamp::from_millisecond(clamped).map_or(0, |instant| {
            i64::from(self.zone.to_offset(instant).seconds()) * 1000
        })
    }

    /// The wall-clock fields of `instant` here.
    #[must_use]
    pub fn parts(&self, instant: DateTimeUtc) -> Parts {
        Parts::of_millis(instant.0 + self.offset_millis(instant.0))
    }

    /// The instant at which the wall clock here shows `parts`
    /// (`DateTime.makeZoned` with `adjustForTimeZone`, and the resolution of
    /// `DateTime.mutate`). `None` outside a `Date`'s range.
    #[must_use]
    pub fn resolve(&self, parts: Parts, disambiguation: Disambiguation) -> Option<DateTimeUtc> {
        let wall = parts.to_millis();
        DateTimeUtc::from_millis(self.instant_of_wall(wall, disambiguation))
    }

    /// Effect's `makeZonedFromAdjusted`.
    fn instant_of_wall(&self, wall: i64, disambiguation: Disambiguation) -> i64 {
        let before = self.offset_millis(wall - DAY_MILLIS);
        let after = self.offset_millis(wall + DAY_MILLIS);
        if before == after {
            return wall - before;
        }
        if before < after {
            // The clock jumps forward.
            if self.offset_millis(wall - after) == after {
                return wall - after;
            }
            let shifted = wall - before;
            let in_gap = shifted + self.offset_millis(shifted) != wall;
            if in_gap && disambiguation == Disambiguation::Earlier {
                return wall - after;
            }
            return shifted;
        }
        if self.offset_millis(wall - before) == before {
            let first = wall - before;
            if disambiguation != Disambiguation::Later
                || self.offset_millis(first + before - after) == before
            {
                return first;
            }
        }
        wall - after
    }
}

/// An instant in milliseconds since the Unix epoch: `DateTime.Utc`.
///
/// It serializes as upstream stores it, `2026-01-02T03:04:05.006Z`, and
/// deserializes what `Schema.DateTimeUtcFromString` accepts, reading a time
/// without a zone as UTC.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct DateTimeUtc(i64);

impl DateTimeUtc {
    /// `None` outside a `Date`'s range.
    #[must_use]
    pub const fn from_millis(millis: i64) -> Option<Self> {
        if millis < -MAX_MILLIS || millis > MAX_MILLIS {
            None
        } else {
            Some(Self(millis))
        }
    }

    /// The clock's time, held to a `Date`'s range.
    #[must_use]
    pub fn now(clock: &dyn crate::Clock) -> Self {
        Self(clock.now_millis().clamp(-MAX_MILLIS, MAX_MILLIS))
    }

    /// `DateTime.toEpochMillis`.
    #[must_use]
    pub const fn millis(self) -> i64 {
        self.0
    }

    /// `DateTime.make` of a string: `new Date(text)`, except that a time with
    /// no zone is UTC. `local` is the server's zone, which `new Date` still
    /// falls back to for some strings that only look as if they named one
    /// (`2024-13`).
    #[must_use]
    pub fn parse_in(text: &str, local: &Zone) -> Option<Self> {
        let millis = if has_zone(text) || is_date_only(text) {
            date_parse_in(text, local)
        } else {
            date_parse_in(&format!("{text}Z"), local)
        };
        millis.map(Self)
    }

    /// [`parse_in`](Self::parse_in) on a server that runs in UTC.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        Self::parse_in(text, &Zone::utc())
    }

    /// Moves by milliseconds; `None` outside a `Date`'s range.
    #[must_use]
    pub const fn checked_add_millis(self, millis: i64) -> Option<Self> {
        match self.0.checked_add(millis) {
            Some(sum) => Self::from_millis(sum),
            None => None,
        }
    }

    /// The fields in UTC (`DateTime.toPartsUtc`).
    #[must_use]
    pub fn parts(self) -> Parts {
        Parts::of_millis(self.0)
    }

    /// `DateTime.formatIso`: `Date.prototype.toISOString`.
    #[must_use]
    pub fn format_iso(self) -> String {
        let parts = self.parts();
        let year = match parts.year {
            0..=9999 => format!("{:04}", parts.year),
            year if year < 0 => format!("-{:06}", -year),
            year => format!("+{year:06}"),
        };
        format!(
            "{year}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z",
            parts.month, parts.day, parts.hour, parts.minute, parts.second, parts.millisecond
        )
    }

    /// `DateTime.formatIsoDateUtc`: what stands before the `T`.
    #[must_use]
    pub fn format_iso_date(self) -> String {
        let mut text = self.format_iso();
        text.truncate(text.find('T').unwrap_or(text.len()));
        text
    }
}

impl fmt::Display for DateTimeUtc {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.format_iso())
    }
}

impl Serialize for DateTimeUtc {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.format_iso())
    }
}

impl<'de> Deserialize<'de> for DateTimeUtc {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        Self::parse(&text).ok_or_else(|| D::Error::custom("Expected a valid UTC DateTime string"))
    }
}

/// `Date.parse(text)` in milliseconds, `None` for `NaN`. `local` is the zone
/// of a time that names none.
#[must_use]
pub fn date_parse_in(text: &str, local: &Zone) -> Option<i64> {
    let parsed = date_parse::parse(text)?;
    // `MakeDay` gives NaN far outside a Date's range.
    if parsed.year.abs() > 1_000_000 {
        return None;
    }
    let wall = days_from_civil(parsed.year, parsed.month, parsed.day) * DAY_MILLIS + parsed.millis;
    let millis = match parsed.offset {
        Some(seconds) => wall - seconds * 1000,
        None if wall.abs() > MAX_MILLIS + DAY_MILLIS => return None,
        None => local.instant_of_wall(wall, Disambiguation::Compatible),
    };
    DateTimeUtc::from_millis(millis).map(DateTimeUtc::millis)
}

/// Effect's test for a date string that names no zone.
fn has_zone(input: &str) -> bool {
    let without = without_comments(input);
    let text = trim_end(&without);
    if text.ends_with(']') {
        return true;
    }
    let Some(first) = text.find(|ch: char| ch.is_ascii_digit()) else {
        return false;
    };
    let date = text[first..].to_ascii_lowercase();
    let bytes = date.as_bytes();
    offset_sign(bytes) || zone_name(bytes)
}

/// `/\+|(?<![a-z\d])-|[ap]m-|\d:\D*\d+(?:\.\d+)?-/`
fn offset_sign(text: &[u8]) -> bool {
    let digits_end = |mut at: usize| {
        while text.get(at).is_some_and(u8::is_ascii_digit) {
            at += 1;
        }
        at
    };
    (0..text.len()).any(|at| {
        let rest = &text[at..];
        match rest[0] {
            b'+' => true,
            b'-' => at == 0 || !text[at - 1].is_ascii_alphanumeric(),
            b'a' | b'p' => rest[1..].starts_with(b"m-"),
            digit if digit.is_ascii_digit() && rest.get(1) == Some(&b':') => {
                let Some(start) = (at + 2..text.len()).find(|&i| text[i].is_ascii_digit()) else {
                    return false;
                };
                let mut end = digits_end(start);
                if text.get(end) == Some(&b'.') && digits_end(end + 1) > end + 1 {
                    end = digits_end(end + 1);
                }
                text.get(end) == Some(&b'-')
            }
            _ => false,
        }
    })
}

/// `/(?:^|[^a-z])(?:z|gmt|utc?|[ecmp][sd]t)(?![a-z])/`
fn zone_name(text: &[u8]) -> bool {
    text.split(|byte| !byte.is_ascii_lowercase()).any(|word| {
        matches!(
            word,
            b"z" | b"gmt" | b"ut" | b"utc" | [b'e' | b'c' | b'm' | b'p', b's' | b'd', b't']
        )
    })
}

/// Effect's `withoutComments`.
fn without_comments(input: &str) -> String {
    let Some(first) = input.find('(') else {
        return input.to_owned();
    };
    let mut result = format!("{} ", &input[..first]);
    let mut depth = 1usize;
    for ch in input[first + 1..].chars() {
        if ch == '(' {
            if depth == 0 {
                result.push(' ');
            }
            depth += 1;
        } else if depth == 0 {
            result.push(ch);
        } else if ch == ')' {
            depth -= 1;
        }
    }
    result
}

/// `/^(?:[+-]\d{6}|\d{4})(?:-\d{2}(?:-\d{2})?)?$/`
fn is_date_only(input: &str) -> bool {
    if input.chars().any(is_js_whitespace) {
        return false;
    }
    let mut parts = input.as_bytes();
    let year = if matches!(parts.first(), Some(b'+' | b'-')) {
        7
    } else {
        4
    };
    let digits = |text: &[u8]| text.iter().all(u8::is_ascii_digit);
    if parts.len() < year || !digits(&parts[usize::from(year == 7)..year]) {
        return false;
    }
    parts = &parts[year..];
    for _ in 0..2 {
        match parts {
            [b'-', a, b, rest @ ..] if digits(&[*a, *b]) => parts = rest,
            _ => break,
        }
    }
    parts.is_empty()
}
