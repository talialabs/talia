//! Effect's `Duration`: what upstream reads from settings, flags and workflow
//! options, and how it prints one in a message.

use serde::{Deserialize, Deserializer, Serialize, Serializer};

const MILLI: i128 = 1_000_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Duration {
    NegativeInfinity,
    Nanos(i128),
    Infinity,
}

/// The nanoseconds of `digits` (`-?\d+(\.\d+)?`) times `scale`, ties rounded
/// away from zero. `None` when it does not fit.
fn exact_nanos(text: &str, scale: i128) -> Option<i128> {
    let (negative, text) = match text.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, text),
    };
    let (whole, fraction) = text.split_once('.').unwrap_or((text, ""));
    // Digits past the 24th cannot move a nanosecond of any unit.
    let fraction = &fraction[..fraction.len().min(24)];
    let mut units = 1;
    let mut value: i128 = whole.parse().ok()?;
    for digit in fraction.bytes() {
        value = value
            .checked_mul(10)?
            .checked_add(i128::from(digit - b'0'))?;
        units *= 10;
    }
    let scaled = value.checked_mul(scale)?;
    let rounded = scaled / units + i128::from(scaled % units * 2 >= units);
    Some(if negative { -rounded } else { rounded })
}

fn is_decimal(text: &str) -> bool {
    let digits = |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
    let text = text.strip_prefix('-').unwrap_or(text);
    match text.split_once('.') {
        Some((whole, fraction)) => digits(whole) && digits(fraction),
        None => digits(text),
    }
}

impl Duration {
    pub const ZERO: Self = Self::Nanos(0);

    /// `Duration.millis`: a fraction is rounded to nanoseconds, `NaN` is zero.
    #[must_use]
    #[allow(clippy::cast_possible_truncation, clippy::cast_precision_loss)]
    pub fn from_millis(millis: f64) -> Self {
        if millis.is_nan() {
            Self::ZERO
        } else if millis.is_infinite() {
            if millis > 0.0 {
                Self::Infinity
            } else {
                Self::NegativeInfinity
            }
        } else if millis.fract() == 0.0 {
            Self::Nanos((millis as i128).saturating_mul(MILLI))
        } else {
            Self::Nanos((millis * 1e6).round() as i128)
        }
    }

    /// An `[seconds, nanos]` pair.
    #[must_use]
    #[allow(clippy::cast_possible_truncation)]
    pub fn from_hrtime(seconds: f64, nanos: f64) -> Self {
        if seconds.is_nan() || nanos.is_nan() {
            return Self::ZERO;
        }
        if seconds == f64::NEG_INFINITY || nanos == f64::NEG_INFINITY {
            return Self::NegativeInfinity;
        }
        if seconds == f64::INFINITY || nanos == f64::INFINITY {
            return Self::Infinity;
        }
        if seconds.fract() == 0.0 && nanos.fract() == 0.0 {
            Self::Nanos((seconds as i128) * 1_000_000_000 + nanos as i128)
        } else {
            Self::Nanos((seconds * 1e9 + nanos).round() as i128)
        }
    }

    /// `Duration.fromInput` of a string: `"5 seconds"`, `"-1.5 hours"`,
    /// `"Infinity"`.
    #[must_use]
    pub fn parse(input: &str) -> Option<Self> {
        match input {
            "Infinity" => return Some(Self::Infinity),
            "-Infinity" => return Some(Self::NegativeInfinity),
            _ => {}
        }
        let end = input.find(crate::js::is_js_whitespace)?;
        let (value, rest) = input.split_at(end);
        let unit = crate::js::trim_start(rest);
        if !is_decimal(value) {
            return None;
        }
        let scale: i128 = match unit {
            "nano" | "nanos" => 1,
            "micro" | "micros" => 1000,
            "milli" | "millis" => MILLI,
            "second" | "seconds" => 1000 * MILLI,
            "minute" | "minutes" => 60_000 * MILLI,
            "hour" | "hours" => 3_600_000 * MILLI,
            "day" | "days" => 86_400_000 * MILLI,
            "week" | "weeks" => 604_800_000 * MILLI,
            _ => return None,
        };
        exact_nanos(value, scale).map(Self::Nanos)
    }

    /// `Duration.toMillis`.
    #[must_use]
    #[allow(clippy::cast_precision_loss)]
    pub fn as_millis(self) -> f64 {
        match self {
            Self::Infinity => f64::INFINITY,
            Self::NegativeInfinity => f64::NEG_INFINITY,
            Self::Nanos(nanos) if nanos % MILLI == 0 => (nanos / MILLI) as f64,
            Self::Nanos(nanos) => nanos as f64 / 1e6,
        }
    }

    /// For sleeping: negative is zero, infinite is the longest there is.
    #[must_use]
    pub fn to_std(self) -> std::time::Duration {
        match self {
            Self::Infinity => std::time::Duration::MAX,
            Self::NegativeInfinity => std::time::Duration::ZERO,
            Self::Nanos(nanos) => {
                let nanos = u128::try_from(nanos).unwrap_or(0);
                let seconds = u64::try_from(nanos / 1_000_000_000).unwrap_or(u64::MAX);
                std::time::Duration::new(seconds, u32::try_from(nanos % 1_000_000_000).unwrap_or(0))
            }
        }
    }

    /// `Duration.format`: `"1d 2h 3m 4s 5ms 6ns"`.
    #[must_use]
    pub fn format(self) -> String {
        let nanos = match self {
            Self::Infinity => return "Infinity".to_owned(),
            Self::NegativeInfinity => return "-Infinity".to_owned(),
            Self::Nanos(0) => return "0".to_owned(),
            Self::Nanos(nanos) => nanos,
        };
        let abs = nanos.unsigned_abs();
        let millis = abs / 1_000_000;
        let pieces = [
            (millis / 86_400_000, "d"),
            (millis / 3_600_000 % 24, "h"),
            (millis / 60_000 % 60, "m"),
            (millis / 1000 % 60, "s"),
            (millis % 1000, "ms"),
            (abs % 1_000_000, "ns"),
        ];
        let text: Vec<String> = pieces
            .iter()
            .filter(|(value, _)| *value != 0)
            .map(|(value, unit)| format!("{value}{unit}"))
            .collect();
        let sign = if nanos < 0 { "-" } else { "" };
        format!("{sign}{}", text.join(" "))
    }
}

impl From<std::time::Duration> for Duration {
    fn from(duration: std::time::Duration) -> Self {
        Self::Nanos(i128::try_from(duration.as_nanos()).unwrap_or(i128::MAX))
    }
}

/// As `Schema.DurationFromMillis` encodes: a number of milliseconds, which
/// JSON writes as `null` when infinite.
impl Serialize for Duration {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_f64(self.as_millis())
    }
}

impl<'de> Deserialize<'de> for Duration {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        f64::deserialize(deserializer).map(Self::from_millis)
    }
}
