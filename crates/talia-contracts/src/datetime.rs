//! `Schema.DateTimeUtc` on the wire.
//!
//! The instant, its parsing (`new Date(text)`, a time with no zone being UTC)
//! and its `toISOString` form are [`talia_prims::DateTimeUtc`]. This type only
//! gives it the signatures the users of this crate call: a parse that returns
//! an error they can pass on, and the `epoch_millis` names.

use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// A `Schema.DateTimeUtc`: an instant with millisecond precision, within a
/// JavaScript `Date`'s range.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct DateTimeUtc(talia_prims::DateTimeUtc);

/// A string that upstream's `DateTime.make` refuses.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("Expected a valid UTC DateTime string, got {0:?}")]
pub struct DateTimeParseError(String);

impl DateTimeUtc {
    pub const UNIX_EPOCH: Self = match Self::from_epoch_millis(0) {
        Some(epoch) => epoch,
        None => panic!("zero is in a Date's range"),
    };

    /// `None` outside a `Date`'s range.
    #[must_use]
    pub const fn from_epoch_millis(epoch_millis: i64) -> Option<Self> {
        match talia_prims::DateTimeUtc::from_millis(epoch_millis) {
            Some(instant) => Some(Self(instant)),
            None => None,
        }
    }

    #[must_use]
    pub const fn epoch_millis(self) -> i64 {
        self.0.millis()
    }

    /// Reads what upstream's decoder reads.
    ///
    /// # Errors
    ///
    /// When `new Date` would give an invalid date.
    pub fn parse(text: &str) -> Result<Self, DateTimeParseError> {
        talia_prims::DateTimeUtc::parse(text)
            .map(Self)
            .ok_or_else(|| DateTimeParseError(text.to_owned()))
    }
}

impl From<talia_prims::DateTimeUtc> for DateTimeUtc {
    fn from(instant: talia_prims::DateTimeUtc) -> Self {
        Self(instant)
    }
}

impl From<DateTimeUtc> for talia_prims::DateTimeUtc {
    fn from(instant: DateTimeUtc) -> Self {
        instant.0
    }
}

impl fmt::Display for DateTimeUtc {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(formatter)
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
        self.0.serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for DateTimeUtc {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        talia_prims::DateTimeUtc::deserialize(deserializer).map(Self)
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

    /// Upstream's decoder accepts these (checked in Node): a day past the
    /// month's end rolls over, and a time without a zone is UTC.
    #[test]
    fn reads_what_new_date_reads() {
        let read = |text: &str| DateTimeUtc::parse(text).unwrap().to_string();
        assert_eq!(read("2025-02-30"), "2025-03-02T00:00:00.000Z");
        assert_eq!(read("2025-12-07T18:30:45"), "2025-12-07T18:30:45.000Z");
    }

    #[test]
    fn rejects_what_it_cannot_place() {
        for text in [
            "",
            "yesterday",
            "2025-13-01",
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
