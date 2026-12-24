//! How the usage page writes numbers and times, as `usageFormat.ts` does for `en-US`.

use jiff::Timestamp;
use jiff::tz::TimeZone;

use crate::time::Millis;

/// `toFixed`, or with `shortest` the rounding of `Intl.NumberFormat`: halves go up, of the number's
/// exact digits or of the shortest ones that name it.
pub(crate) fn fixed(value: f64, digits: usize, shortest: bool) -> String {
    let value = value.abs();
    let written = if shortest {
        format!("{value}")
    } else {
        format!("{value:.40}")
    };
    let (whole, rest) = written.split_once('.').unwrap_or((&written, ""));
    let up = rest
        .as_bytes()
        .get(digits)
        .is_some_and(|&next| next >= b'5');
    let mut all: Vec<u8> = whole
        .bytes()
        .chain(rest.bytes().chain(std::iter::repeat(b'0')).take(digits))
        .collect();
    if up {
        let mut at = all.len();
        loop {
            if at == 0 {
                all.insert(0, b'1');
                break;
            }
            at -= 1;
            if all[at] == b'9' {
                all[at] = b'0';
            } else {
                all[at] += 1;
                break;
            }
        }
    }
    let point = all.len() - digits;
    let mut out: String = all[..point].iter().map(|&byte| byte as char).collect();
    if digits > 0 {
        out.push('.');
        out.extend(all[point..].iter().map(|&byte| byte as char));
    }
    out
}

/// With commas between thousands.
pub(crate) fn grouped(number: &str) -> String {
    let (whole, rest) = number.split_once('.').unwrap_or((number, ""));
    let mut out = String::new();
    for (at, digit) in whole.chars().enumerate() {
        if at > 0 && (whole.len() - at).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    if !rest.is_empty() {
        out.push('.');
        out.push_str(rest);
    }
    out
}

#[must_use]
pub fn usd(value: f64) -> String {
    let sign = if value < 0.0 { "-" } else { "" };
    format!("{sign}${}", grouped(&fixed(value, 2, true)))
}

/// A whole number.
#[must_use]
pub fn count(value: f64) -> String {
    // `Math.round`.
    let value = (value + 0.5).floor();
    let sign = if value < 0.0 { "-" } else { "" };
    format!("{sign}{}", grouped(&fixed(value, 0, true)))
}

/// `1.23M`, `999`, `12.5K`.
#[must_use]
pub fn tokens(value: f64) -> String {
    if (value + 0.5).floor().abs() < 1e3 {
        return count(value);
    }
    const SUFFIXES: [&str; 4] = ["K", "M", "B", "T"];
    // The unit is chosen as after rounding, so that 999,999 reads 1M.
    let mut unit = 0;
    let mut scale = 1e3;
    while value.abs() / scale >= 999.5 && unit < SUFFIXES.len() - 1 {
        unit += 1;
        scale *= 1e3;
    }
    let abs = value.abs() / scale;
    let digits: usize = match abs {
        100.0.. => 0,
        10.0.. => 1,
        _ => 2,
    };
    let shift = [1.0, 10.0, 100.0][digits];
    let rounded = (value.abs() / (scale / shift) + 0.5).floor() / shift;
    let mut written = fixed(rounded, digits, false);
    // Only zeros after the point go.
    if let Some((whole, rest)) = written.split_once('.')
        && rest.bytes().all(|byte| byte == b'0')
    {
        written = whole.to_owned();
    }
    let sign = if value < 0.0 { "-" } else { "" };
    format!("{sign}{written}{}", SUFFIXES[unit])
}

/// A share of one as percent, with one digit. It reads neither 0% nor 100% short of them.
#[must_use]
pub fn percent(share: f64) -> String {
    let write = |percent: f64| {
        let rounded: f64 = fixed(percent, 1, false).parse().unwrap_or_default();
        let sign = if percent < 0.0 && rounded != 0.0 {
            "-"
        } else {
            ""
        };
        format!("{sign}{}%", grouped(&fixed(rounded, 1, true)))
    };
    let percent = share * 100.0;
    if percent > 0.0 && percent < 0.1 {
        return format!("<{}", write(0.1));
    }
    if percent < 100.0 && percent > 100.0 - 0.1 {
        return format!(">{}", write(100.0 - 0.1));
    }
    write(percent)
}

/// `2026-12-03` as `Dec 3`.
#[must_use]
pub fn day_short(day: &str) -> String {
    match day.parse::<jiff::civil::Date>() {
        Ok(date) => date.strftime("%b %-d").to_string(),
        Err(_) => day.to_owned(),
    }
}

fn hour(at: &jiff::ZonedDateTime, hour12: bool) -> String {
    if hour12 {
        at.strftime("%-I %p").to_string()
    } else {
        at.strftime("%H:00").to_string()
    }
}

/// The short name `en-US` gives a zone: letters for those of the United States, else the offset.
fn zone_name(at: &jiff::ZonedDateTime) -> String {
    let letters = at.strftime("%Z").to_string();
    const NAMED: [&str; 11] = [
        "EST", "EDT", "CST", "CDT", "MST", "MDT", "PST", "PDT", "AKST", "AKDT", "HST",
    ];
    if NAMED.contains(&letters.as_str()) {
        return letters;
    }
    let minutes = at.offset().seconds() / 60;
    let sign = if minutes < 0 { '-' } else { '+' };
    let (hours, minutes) = (minutes.abs() / 60, minutes.abs() % 60);
    match minutes {
        0 => format!("GMT{sign}{hours}"),
        _ => format!("GMT{sign}{hours}:{minutes:02}"),
    }
}

/// `3 PM`. An hour that the clock shows twice says its zone.
#[must_use]
pub fn hour_short(at: Millis, zone: &TimeZone, hour12: bool) -> String {
    let Ok(instant) = Timestamp::from_millisecond(at) else {
        return String::new();
    };
    let zoned = instant.to_zoned_datetime(zone.clone());
    let wall = |at: &jiff::ZonedDateTime| (at.date(), at.hour());
    let repeated = [-1_i64, 1].into_iter().any(|step| {
        Timestamp::from_millisecond(at + step * 3_600_000)
            .is_ok_and(|other| wall(&other.to_zoned_datetime(zone.clone())) == wall(&zoned))
    });
    if repeated {
        format!("{} {}", hour(&zoned, hour12), zone_name(&zoned))
    } else {
        hour(&zoned, hour12)
    }
}

/// `Dec 3, 3 PM`.
#[must_use]
pub fn date_time_short(at: Millis, zone: &TimeZone, hour12: bool) -> String {
    let Ok(instant) = Timestamp::from_millisecond(at) else {
        return String::new();
    };
    let zoned = instant.to_zoned_datetime(zone.clone());
    format!("{}, {}", zoned.strftime("%b %-d"), hour(&zoned, hour12))
}

/// `3 PM today`, `3 PM yesterday`, and else with its date (`formatRelativeHourShort`).
#[must_use]
pub fn relative_hour(at: Millis, reference: Millis, zone: &TimeZone, hour12: bool) -> String {
    let day = |at: Millis| {
        Timestamp::from_millisecond(at)
            .ok()
            .map(|at| at.to_zoned_datetime(zone.clone()).date())
    };
    let (Some(then), Some(now)) = (day(at), day(reference)) else {
        return date_time_short(at, zone, hour12);
    };
    if then == now {
        format!("{} today", hour_short(at, zone, hour12))
    } else if now.yesterday().is_ok_and(|yesterday| yesterday == then) {
        format!("{} yesterday", hour_short(at, zone, hour12))
    } else {
        date_time_short(at, zone, hour12)
    }
}
