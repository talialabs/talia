//! Dates as upstream reads and writes them; `talia-prims` has the parser.

use talia_prims::datetime::{DateTimeUtc, Zone, date_parse_in};

/// `DateTime.make(text)` in milliseconds, on a server that runs in UTC.
pub(crate) fn date_time_from_string(text: &str) -> Option<f64> {
    DateTimeUtc::parse(text).map(|time| time.millis() as f64)
}

/// `Date.parse(text)`, on a server that runs in UTC.
pub(crate) fn parse(text: &str) -> Option<f64> {
    date_parse_in(text, &Zone::utc()).map(|millis| millis as f64)
}

/// `toISOString`; empty outside a `Date`'s range, which no parse gives.
pub(crate) fn to_iso_string(millis: f64) -> String {
    DateTimeUtc::from_millis(millis as i64)
        .map(DateTimeUtc::format_iso)
        .unwrap_or_default()
}
