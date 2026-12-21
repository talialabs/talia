//! `Schema.DateTimeUtc` on the wire.

use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// A `Schema.DateTimeUtc`: an instant with millisecond precision.
///
/// Upstream writes it with `DateTime.formatIso`, which is JavaScript's
/// `Date.prototype.toISOString`: `1970-01-01T00:00:00.000Z`, always UTC and
/// always three fraction digits. This type writes exactly that.
///
/// Reading is stricter than upstream, which accepts whatever `new Date(string)`
/// does. This accepts ISO 8601 dates and date-times with `Z` or a numeric
/// offset, and a date on its own. Upstream's own clients only send the form
/// above.
///
/// Fields upstream declares as `IsoDateTime` are plain strings there and here.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct DateTimeUtc {
    epoch_millis: i64,
}

/// A string is not a timestamp this crate can read.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("not an ISO 8601 UTC timestamp: {0:?}")]
pub struct DateTimeParseError(String);

/// JavaScript dates cover 100,000,000 days either side of the epoch.
const MAX_EPOCH_MILLIS: i64 = 8_640_000_000_000_000;
const MILLIS_PER_DAY: i64 = 86_400_000;

impl DateTimeUtc {
    /// The Unix epoch, where upstream's test clock starts.
    pub const UNIX_EPOCH: Self = Self { epoch_millis: 0 };

    /// From milliseconds since the Unix epoch. `None` outside JavaScript's date range.
    #[must_use]
    pub const fn from_epoch_millis(epoch_millis: i64) -> Option<Self> {
        if epoch_millis.abs() <= MAX_EPOCH_MILLIS {
            Some(Self { epoch_millis })
        } else {
            None
        }
    }

    /// Milliseconds since the Unix epoch.
    #[must_use]
    pub const fn epoch_millis(self) -> i64 {
        self.epoch_millis
    }

    /// Parses an ISO 8601 timestamp.
    ///
    /// # Errors
    ///
    /// Fails when the string is not one of the forms described on the type.
    pub fn parse(text: &str) -> Result<Self, DateTimeParseError> {
        parse(text)
            .and_then(Self::from_epoch_millis)
            .ok_or_else(|| DateTimeParseError(text.to_owned()))
    }
}

/// Days since the epoch for a proleptic Gregorian date. Howard Hinnant's `days_from_civil`.
const fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let year_of_era = year.rem_euclid(400);
    let day_of_year = (153 * (if month > 2 { month - 3 } else { month + 9 }) + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

/// The inverse of [`days_from_civil`]: `(year, month, day)`.
const fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let shifted = days + 719_468;
    let era = shifted.div_euclid(146_097);
    let day_of_era = shifted.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_index + 2) / 5 + 1;
    let month = if month_index < 10 {
        month_index + 3
    } else {
        month_index - 9
    };
    let year = year_of_era + era * 400 + if month <= 2 { 1 } else { 0 };
    (year, month, day)
}

const fn days_in_month(year: i64, month: i64) -> i64 {
    match month {
        4 | 6 | 9 | 11 => 30,
        2 if year % 4 == 0 && (year % 100 != 0 || year % 400 == 0) => 29,
        2 => 28,
        _ => 31,
    }
}

/// Reads exactly `count` ASCII digits from the front of `text`.
fn digits(text: &mut &str, count: usize) -> Option<i64> {
    let head = text.get(..count)?;
    if !head.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    *text = &text[count..];
    head.parse().ok()
}

fn eat(text: &mut &str, expected: char) -> bool {
    match text.strip_prefix(expected) {
        Some(rest) => {
            *text = rest;
            true
        }
        None => false,
    }
}

fn parse(text: &str) -> Option<i64> {
    let mut rest = text;
    // Four-digit years, or JavaScript's expanded form: a sign and six digits.
    let year = if eat(&mut rest, '+') {
        digits(&mut rest, 6)?
    } else if eat(&mut rest, '-') {
        -digits(&mut rest, 6)?
    } else {
        digits(&mut rest, 4)?
    };
    if !eat(&mut rest, '-') {
        return None;
    }
    let month = digits(&mut rest, 2)?;
    if !eat(&mut rest, '-') {
        return None;
    }
    let day = digits(&mut rest, 2)?;
    if !(1..=12).contains(&month) || day < 1 || day > days_in_month(year, month) {
        return None;
    }
    let date_millis = days_from_civil(year, month, day) * MILLIS_PER_DAY;
    if rest.is_empty() {
        // A date on its own is midnight UTC in JavaScript.
        return Some(date_millis);
    }
    if !eat(&mut rest, 'T') && !eat(&mut rest, 't') && !eat(&mut rest, ' ') {
        return None;
    }
    let hour = digits(&mut rest, 2)?;
    if !eat(&mut rest, ':') {
        return None;
    }
    let minute = digits(&mut rest, 2)?;
    let mut second = 0;
    let mut millis = 0;
    if eat(&mut rest, ':') {
        second = digits(&mut rest, 2)?;
        if eat(&mut rest, '.') {
            let fraction_len = rest.bytes().take_while(u8::is_ascii_digit).count();
            if fraction_len == 0 {
                return None;
            }
            // JavaScript keeps milliseconds and drops the rest.
            let mut scale = 100;
            for byte in rest.bytes().take(fraction_len.min(3)) {
                millis += i64::from(byte - b'0') * scale;
                scale /= 10;
            }
            rest = &rest[fraction_len..];
        }
    }
    if hour > 24
        || minute > 59
        || second > 59
        || (hour == 24 && (minute, second, millis) != (0, 0, 0))
    {
        return None;
    }
    let offset_minutes = if eat(&mut rest, 'Z') || eat(&mut rest, 'z') {
        0
    } else {
        let sign = if eat(&mut rest, '+') {
            1
        } else if eat(&mut rest, '-') {
            -1
        } else {
            // No zone: JavaScript would use the machine's local time. Not accepted.
            return None;
        };
        let offset_hour = digits(&mut rest, 2)?;
        let _ = eat(&mut rest, ':');
        let offset_minute = digits(&mut rest, 2)?;
        if offset_hour > 23 || offset_minute > 59 {
            return None;
        }
        sign * (offset_hour * 60 + offset_minute)
    };
    if !rest.is_empty() {
        return None;
    }
    Some(date_millis + ((hour * 60 + minute - offset_minutes) * 60 + second) * 1_000 + millis)
}

impl fmt::Display for DateTimeUtc {
    /// `Date.prototype.toISOString`.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let days = self.epoch_millis.div_euclid(MILLIS_PER_DAY);
        let in_day = self.epoch_millis.rem_euclid(MILLIS_PER_DAY);
        let (year, month, day) = civil_from_days(days);
        if (0..=9999).contains(&year) {
            write!(formatter, "{year:04}")?;
        } else {
            write!(
                formatter,
                "{}{:06}",
                if year < 0 { '-' } else { '+' },
                year.abs()
            )?;
        }
        write!(
            formatter,
            "-{month:02}-{day:02}T{:02}:{:02}:{:02}.{:03}Z",
            in_day / 3_600_000,
            in_day / 60_000 % 60,
            in_day / 1_000 % 60,
            in_day % 1_000
        )
    }
}

impl std::str::FromStr for DateTimeUtc {
    type Err = DateTimeParseError;

    fn from_str(text: &str) -> Result<Self, DateTimeParseError> {
        Self::parse(text)
    }
}

impl Serialize for DateTimeUtc {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for DateTimeUtc {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = <std::borrow::Cow<'de, str>>::deserialize(deserializer)?;
        Self::parse(&text).map_err(serde::de::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::DateTimeUtc;

    fn round_trip(text: &str) {
        assert_eq!(DateTimeUtc::parse(text).unwrap().to_string(), text);
    }

    #[test]
    fn writes_what_to_iso_string_writes() {
        assert_eq!(
            DateTimeUtc::UNIX_EPOCH.to_string(),
            "1970-01-01T00:00:00.000Z"
        );
        assert_eq!(
            DateTimeUtc::from_epoch_millis(1_765_132_245_678)
                .unwrap()
                .to_string(),
            "2025-12-07T18:30:45.678Z"
        );
        assert_eq!(
            DateTimeUtc::from_epoch_millis(-1).unwrap().to_string(),
            "1969-12-31T23:59:59.999Z"
        );
        // Values checked against `new Date(ms).toISOString()` in Node.
        assert_eq!(
            DateTimeUtc::from_epoch_millis(951_782_400_000)
                .unwrap()
                .to_string(),
            "2000-02-29T00:00:00.000Z"
        );
        assert_eq!(
            DateTimeUtc::from_epoch_millis(253_402_300_800_000)
                .unwrap()
                .to_string(),
            "+010000-01-01T00:00:00.000Z"
        );
        assert_eq!(
            DateTimeUtc::from_epoch_millis(-62_198_755_200_000)
                .unwrap()
                .to_string(),
            "-000001-01-01T00:00:00.000Z"
        );
        assert_eq!(
            DateTimeUtc::from_epoch_millis(8_640_000_000_000_000)
                .unwrap()
                .to_string(),
            "+275760-09-13T00:00:00.000Z"
        );
        assert!(DateTimeUtc::from_epoch_millis(8_640_000_000_000_001).is_none());
    }

    #[test]
    fn canonical_strings_round_trip() {
        round_trip("1970-01-01T00:00:00.000Z");
        round_trip("1970-01-01T00:00:01.250Z");
        round_trip("2024-02-29T23:59:59.999Z");
        round_trip("0001-01-01T00:00:00.000Z");
        round_trip("+010000-01-01T00:00:00.000Z");
    }

    #[test]
    fn reads_other_iso_forms() {
        let millis = |text: &str| DateTimeUtc::parse(text).unwrap().epoch_millis();
        assert_eq!(millis("2025-12-07"), 1_765_065_600_000);
        assert_eq!(millis("2025-12-07T18:30Z"), 1_765_132_200_000);
        assert_eq!(millis("2025-12-07T18:30:45Z"), 1_765_132_245_000);
        assert_eq!(millis("2025-12-07T18:30:45.6789Z"), 1_765_132_245_678);
        assert_eq!(millis("2025-12-07T19:30:45.678+01:00"), 1_765_132_245_678);
        assert_eq!(millis("2025-12-07T13:00:45.678-0530"), 1_765_132_245_678);
    }

    #[test]
    fn rejects_what_it_cannot_place() {
        for text in [
            "",
            "yesterday",
            "2025-13-01",
            "2025-02-30",
            "2025-12-07T18:30:45",
            "2025-12-07T25:00:00Z",
            "2025-12-07T18:30:45.Z",
        ] {
            assert!(DateTimeUtc::parse(text).is_err(), "{text}");
        }
    }

    #[test]
    fn serde_uses_the_string_form() {
        let value: DateTimeUtc = serde_json::from_str("\"1970-01-01T00:00:00.400Z\"").unwrap();
        assert_eq!(value.epoch_millis(), 400);
        assert_eq!(
            serde_json::to_string(&value).unwrap(),
            "\"1970-01-01T00:00:00.400Z\""
        );
    }
}
