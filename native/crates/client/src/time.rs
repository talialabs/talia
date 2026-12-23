//! Times of the wire, and how they are written for a person.

/// Milliseconds since 1970.
pub type Millis = i64;

/// Reads a time as the server writes it.
#[must_use]
pub fn millis(text: &str) -> Option<Millis> {
    if let Ok(time) = text.parse::<jiff::Timestamp>() {
        return Some(time.as_millisecond());
    }
    // jiff's instants stop a day before the year 9999 does, and "Indefinitely" is its last second.
    let pieces = jiff::fmt::temporal::Pieces::parse(text).ok()?;
    let offset = pieces.to_numeric_offset()?;
    let written = pieces.date().to_datetime(pieces.time()?);
    let epoch = jiff::civil::date(1970, 1, 1).at(0, 0, 0, 0);
    let there = Millis::try_from(written.duration_since(epoch).as_millis()).ok()?;
    Some(there - Millis::from(offset.seconds()) * SECOND)
}

pub(crate) fn optional(text: Option<&String>) -> Option<Millis> {
    millis(text?)
}

const SECOND: Millis = 1_000;
const MINUTE: Millis = 60 * SECOND;
const HOUR: Millis = 60 * MINUTE;
const DAY: Millis = 24 * HOUR;

/// When something was, as under an answer (`formatDayAwareTimestamp` with the clock of `en-US`):
/// `3:04 PM`, `yesterday at 3:04 PM`, `12/20 3:04 PM`.
#[must_use]
pub fn clock(then: Millis, now: Millis) -> String {
    clock_in(then, now, &jiff::tz::TimeZone::system())
}

fn clock_in(then: Millis, now: Millis, zone: &jiff::tz::TimeZone) -> String {
    let at = |millis| {
        let time = jiff::Timestamp::from_millisecond(millis).ok()?;
        Some(time.to_zoned_datetime(zone.clone()))
    };
    let (Some(then), Some(now)) = (at(then), at(now)) else {
        return String::new();
    };
    let time = then.strftime("%-I:%M %p").to_string();
    let day = then.date();
    if day >= now.date() {
        return time;
    }
    if Some(day) == now.date().yesterday().ok() {
        return format!("yesterday at {time}");
    }
    let date = if day.year() == now.date().year() {
        then.strftime("%-m/%-d").to_string()
    } else {
        then.strftime("%-m/%-d/%Y").to_string()
    };
    format!("{date} {time}")
}

/// How long ago something was: `now`, `5m`, `3h`, `2d`.
#[must_use]
pub fn age(then: Millis, now: Millis) -> String {
    match now.saturating_sub(then) {
        ..MINUTE => "now".to_owned(),
        past @ MINUTE..HOUR => format!("{}m", past / MINUTE),
        past @ HOUR..DAY => format!("{}h", past / HOUR),
        past => format!("{}d", past / DAY),
    }
}

/// When [`age`] will next read differently, so that an idle window can sleep until then.
#[must_use]
pub fn age_changes_in(then: Millis, now: Millis) -> Millis {
    let past = now.saturating_sub(then).max(0);
    let unit = match past {
        ..HOUR => MINUTE,
        HOUR..DAY => HOUR,
        _ => DAY,
    };
    unit - past % unit
}

/// How long a turn has run, as the sidebar writes it (`formatWorkingDurationLabel`): `42s`, `4m`,
/// `1h 5m`.
#[must_use]
pub fn working(length: Millis) -> String {
    let seconds = length.max(0) / SECOND;
    match seconds / 60 {
        0 => format!("{seconds}s"),
        minutes @ 1..60 => format!("{minutes}m"),
        minutes => format!("{}h {}m", minutes / 60, minutes % 60),
    }
}

/// When [`working`] will next read differently.
#[must_use]
pub fn working_changes_in(length: Millis) -> Millis {
    let length = length.max(0);
    let unit = if length < MINUTE { SECOND } else { MINUTE };
    unit - length % unit
}

/// How long something took, as the web app writes it: `1.6s`, `42s`, `3m 5s`, `1h 12m 0s`.
#[must_use]
pub fn duration(length: Millis) -> String {
    match length {
        ..1_000 => return format!("{}ms", length.max(1)),
        1_000..10_000 => {
            let tenths = (length + 50) / 100;
            return match tenths % 10 {
                0 => format!("{}s", tenths / 10),
                tenth => format!("{}.{tenth}s", tenths / 10),
            };
        }
        _ => {}
    }
    let seconds = (length + 500) / SECOND;
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    match (hours, minutes) {
        (0, 0) => format!("{seconds}s"),
        (0, _) => format!("{minutes}m {seconds}s"),
        (_, 0) if seconds == 0 => format!("{hours}h"),
        _ => format!("{hours}h {minutes}m {seconds}s"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_time_says_its_day_once_it_is_not_today() {
        let zone = jiff::tz::TimeZone::UTC;
        let at = |text| millis(text).unwrap();
        let now = at("2026-12-22T09:00:00Z");
        let said = |then| clock_in(at(then), now, &zone);
        assert_eq!(said("2026-12-22T00:05:00Z"), "12:05 AM");
        assert_eq!(said("2026-12-21T15:04:00Z"), "yesterday at 3:04 PM");
        assert_eq!(said("2026-12-20T15:04:00Z"), "12/20 3:04 PM");
        assert_eq!(said("2025-12-20T15:04:00Z"), "12/20/2025 3:04 PM");
    }

    #[test]
    fn ages_and_durations_read_as_in_the_web_app() {
        let ages = [0, 59_999, 60_000, 3_600_000, 86_400_000 * 3];
        assert_eq!(
            ages.map(|past| age(0, past)),
            ["now", "now", "1m", "1h", "3d"]
        );
        assert_eq!(age_changes_in(0, 61_000), 59_000);
        let lengths = [340, 1_600, 41_700, 185_000, 4_320_000];
        assert_eq!(
            lengths.map(duration),
            ["340ms", "1.6s", "42s", "3m 5s", "1h 12m 0s"]
        );
    }

    #[test]
    fn a_time_of_the_wire_is_read() {
        assert_eq!(millis("1970-01-01T00:00:01.500Z"), Some(1_500));
        assert_eq!(millis("yesterday"), None);
        // The last times there are, past what jiff takes for an instant (as `Date.parse` has them).
        assert_eq!(
            millis("9999-12-31T23:59:59.000Z"),
            Some(253_402_300_799_000)
        );
        assert_eq!(
            millis("9999-12-31T23:59:59.999Z"),
            Some(253_402_300_799_999)
        );
        assert_eq!(
            millis("9999-12-31T23:30:00+01:00"),
            Some(253_402_295_400_000)
        );
        assert_eq!(millis("9999-12-31T23:59:59"), None);
        assert_eq!(millis("9999-12-32T00:00:00Z"), None);
    }
}
