//! Times of the wire, and how they are written for a person.

use std::cell::Cell;
use std::sync::OnceLock;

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

thread_local! {
    /// What the window draws times with; set where the choices of this device are taken up, on the
    /// window's own thread.
    static HOUR12: Cell<bool> = const { Cell::new(true) };
}

/// Takes the "Time format" setting (`timestampFormat`): `12-hour`, `24-hour`, or what the system
/// does.
pub fn use_format(chosen: &str) {
    HOUR12.set(match chosen {
        "12-hour" => true,
        "24-hour" => false,
        _ => system_hour12(),
    });
}

/// Whether times are written with AM and PM.
#[must_use]
pub fn hour12() -> bool {
    HOUR12.get()
}

/// The system's zone by its IANA name, and its language as a tag (`en-GB`), as a web page is told
/// both. `UTC` and `en-US` where the system does not say.
#[must_use]
pub fn system_place() -> (String, String) {
    static PLACE: OnceLock<(String, String)> = OnceLock::new();
    let place = PLACE.get_or_init(|| {
        let zone = jiff::tz::TimeZone::system();
        let zone = zone.iana_name().unwrap_or("UTC").to_owned();
        let said = ["LC_ALL", "LC_MESSAGES", "LANG"]
            .iter()
            .filter_map(|name| std::env::var(name).ok())
            .find(|value| !value.is_empty());
        (zone, language_tag(said.as_deref().unwrap_or_default()))
    });
    place.clone()
}

/// `en_GB.UTF-8@euro` as `en-GB`.
fn language_tag(locale: &str) -> String {
    let name = locale.split(['.', '@']).next().unwrap_or_default();
    if matches!(name, "" | "C" | "POSIX") {
        return "en-US".to_owned();
    }
    name.replace('_', "-")
}

/// What the system's locale does; a locale that says nothing keeps AM and PM.
fn system_hour12() -> bool {
    static SYSTEM: OnceLock<bool> = OnceLock::new();
    *SYSTEM.get_or_init(|| {
        #[cfg(target_os = "macos")]
        if let Some(chosen) = mac_clock() {
            return chosen;
        }
        let locale = ["LC_ALL", "LC_TIME", "LANG"]
            .iter()
            .filter_map(|name| std::env::var(name).ok())
            .find(|value| !value.is_empty());
        locale.is_none_or(|locale| locale_hour12(&locale))
    })
}

/// What macOS says: its "24-hour time" switch when that was touched, else the region's habit. An
/// app started from the Finder has no `LANG`.
#[cfg(target_os = "macos")]
fn mac_clock() -> Option<bool> {
    let read = |key| {
        let out = std::process::Command::new("defaults")
            .args(["read", "-g", key])
            .output()
            .ok()?;
        out.status
            .success()
            .then(|| String::from_utf8_lossy(&out.stdout).trim().to_owned())
    };
    let is_on = |key| read(key).is_some_and(|value| value.starts_with('1'));
    if is_on("AppleICUForce24HourTime") {
        return Some(false);
    }
    if is_on("AppleICUForce12HourTime") {
        return Some(true);
    }
    read("AppleLocale").map(|locale| locale_hour12(&locale))
}

/// Whether the clock of a POSIX locale name such as `de_DE.UTF-8` has AM and PM.
fn locale_hour12(locale: &str) -> bool {
    let name = locale.split(['.', '@']).next().unwrap_or_default();
    if matches!(name, "C" | "POSIX") {
        return true;
    }
    // A region chosen apart from the language (`en_US@rg=dezzzz`) has the say.
    let other = locale.split_once("@rg=").and_then(|(_, rg)| rg.get(..2));
    let other = other.map(str::to_ascii_uppercase);
    let region = name.split_once('_').map(|(_, region)| region);
    let region = other.as_deref().or(region);
    matches!(
        region,
        Some("US" | "CA" | "AU" | "NZ" | "IN" | "PH" | "PK" | "EG" | "SA" | "KR" | "MX" | "CO")
    )
}

/// The time of day, as the chosen format writes it: `3:04 PM` or `15:04`.
#[must_use]
pub fn of_day(at: &jiff::ZonedDateTime) -> String {
    let format = if hour12() { "%-I:%M %p" } else { "%H:%M" };
    at.strftime(format).to_string()
}

/// The time of day to the second, for what can happen again within a minute.
#[must_use]
pub fn of_day_to_the_second(then: Millis) -> String {
    let Ok(time) = jiff::Timestamp::from_millisecond(then) else {
        return String::new();
    };
    let format = if hour12() { "%-I:%M:%S %p" } else { "%H:%M:%S" };
    let zone = jiff::tz::TimeZone::system();
    time.to_zoned_datetime(zone).strftime(format).to_string()
}

/// The day of something, in full: `Dec 26, 2026`.
#[must_use]
pub fn day(then: Millis) -> String {
    let Ok(time) = jiff::Timestamp::from_millisecond(then) else {
        return String::new();
    };
    let zone = jiff::tz::TimeZone::system();
    time.to_zoned_datetime(zone)
        .strftime("%b %-d, %Y")
        .to_string()
}

/// When something was, as under an answer (`formatDayAwareTimestamp`): `3:04 PM`,
/// `yesterday at 3:04 PM`, `12/20 3:04 PM`.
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
    let time = of_day(&then);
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

/// When something ends that lasts a day at most: `3:04 PM`, `3:04 PM tomorrow`.
#[must_use]
pub fn end(then: Millis, now: Millis) -> String {
    end_in(then, now, &jiff::tz::TimeZone::system())
}

fn end_in(then: Millis, now: Millis, zone: &jiff::tz::TimeZone) -> String {
    let at = |millis| {
        let time = jiff::Timestamp::from_millisecond(millis).ok()?;
        Some(time.to_zoned_datetime(zone.clone()))
    };
    let (Some(then), Some(now)) = (at(then), at(now)) else {
        return String::new();
    };
    let time = of_day(&then);
    if then.date() > now.date() {
        format!("{time} tomorrow")
    } else {
        time
    }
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
    fn a_locales_region_says_how_the_clock_goes() {
        for (locale, twelve) in [
            ("en_US", true),
            ("en_US.UTF-8", true),
            ("en_DE", false),
            ("de_DE@currency=EUR", false),
            ("en_US@rg=dezzzz", false),
            ("C", true),
        ] {
            assert_eq!(locale_hour12(locale), twelve, "{locale}");
        }
    }

    #[test]
    fn the_chosen_format_writes_every_time_of_day() {
        let zone = jiff::tz::TimeZone::UTC;
        let at = jiff::Timestamp::from_millisecond(millis("2026-12-22T15:04:00Z").unwrap());
        let at = at.unwrap().to_zoned_datetime(zone);
        use_format("24-hour");
        assert_eq!(of_day(&at), "15:04");
        use_format("12-hour");
        assert_eq!(of_day(&at), "3:04 PM");
        assert!(locale_hour12("en_US.UTF-8") && locale_hour12("C.UTF-8"));
        assert!(!locale_hour12("de_DE.UTF-8") && !locale_hour12("en_GB"));
        use_format("24-hour");
        use_format("12-hour");
    }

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
    fn an_end_says_that_it_is_tomorrow() {
        let zone = jiff::tz::TimeZone::UTC;
        let at = |text| millis(text).unwrap();
        let now = at("2026-12-31T15:05:00Z");
        let said = |then| end_in(at(then), now, &zone);
        assert_eq!(said("2026-12-31T23:59:00Z"), "11:59 PM");
        assert_eq!(said("2027-01-01T15:04:00Z"), "3:04 PM tomorrow");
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

#[cfg(test)]
mod place_tests {
    #[test]
    fn a_locale_of_the_system_is_said_as_a_web_page_hears_it() {
        assert_eq!(super::language_tag("en_GB.UTF-8"), "en-GB");
        assert_eq!(super::language_tag("de_DE@euro"), "de-DE");
        assert_eq!(super::language_tag("C.UTF-8"), "en-US");
        assert_eq!(super::language_tag(""), "en-US");
    }
}
