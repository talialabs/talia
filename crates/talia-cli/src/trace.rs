//! `talia trace summary` (`cli/trace.ts`): counts, rates and latency of the
//! spans in the server's trace file and its rotated files.

use std::collections::HashMap;
use std::fs::File;
use std::io::{BufRead as _, BufReader, ErrorKind};
use std::path::{Path, PathBuf};

use serde_json::Value;
use talia_prims::collate::locale_compare;
use talia_prims::{DateTimeUtc, Duration};

use crate::Around;
use crate::failure::Failure;
use crate::server;
use crate::spec::Line;

/// The older files the server keeps (`traceMaxFiles`).
const OLDER_FILES: u32 = 10;
const DEFAULT_LIMIT: usize = 25;
/// The furthest a `Date` reaches.
const MAX_DATE_MILLIS: f64 = 8.64e15;

/// `parseDurationInput`: `30m`, or what Effect reads (`15 minutes`).
pub(crate) fn duration(value: &str) -> Option<Duration> {
    let value = talia_prims::js::trim(value);
    let digits = value.len() - value.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    let (amount, unit) = value.split_at(digits);
    let unit = match unit.to_ascii_lowercase().as_str() {
        "ms" => Some("millis"),
        "s" => Some("seconds"),
        "m" => Some("minutes"),
        "h" => Some("hours"),
        "d" => Some("days"),
        "w" => Some("weeks"),
        _ => None,
    };
    match unit.filter(|_| !amount.is_empty()) {
        Some(unit) => Duration::parse(&format!("{amount} {unit}")),
        None => Duration::parse(value),
    }
}

struct Span {
    name: String,
    duration_ms: f64,
    /// Exact when the file holds whole nanoseconds.
    end_exact: Option<i128>,
    end_nanos: f64,
    interrupted: bool,
    failed: bool,
}

fn span(line: &str) -> Option<Span> {
    let raw = talia_json::parse(line).ok()?;
    let raw = raw.as_object()?;
    let name = raw.get("name")?.as_str()?;
    let duration_ms = raw
        .get("durationMs")?
        .as_f64()
        .filter(|ms| ms.is_finite())?;
    let end = raw.get("endTimeUnixNano")?.as_str()?;
    // Each of the three is absent or an object.
    let object = |name: &str| match raw.get(name) {
        None => Some(None),
        Some(Value::Object(object)) => Some(Some(object)),
        Some(_) => None,
    };
    let (exit, status, attributes) = (object("exit")?, object("status")?, object("attributes")?);
    if exit.is_some_and(|exit| !exit.get("_tag").is_some_and(Value::is_string)) {
        return None;
    }
    let text = |name: &str| {
        status
            .and_then(|status| status.get(name))
            .map(Value::as_str)
    };
    if matches!(text("code"), Some(None)) || matches!(text("message"), Some(None)) {
        return None;
    }
    let trimmed = talia_prims::js::trim(end);
    if trimmed.is_empty() {
        return None;
    }
    let digits = end.strip_prefix('-').unwrap_or(end);
    let whole = !digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit());
    let end_nanos: f64 = trimmed.parse().ok()?;
    if end_nanos.is_nan() || (end_nanos / 1e6).abs() > MAX_DATE_MILLIS {
        return None;
    }
    let tag = exit.and_then(|exit| exit.get("_tag")?.as_str());
    let code = text("code").flatten();
    let interrupted = tag == Some("Interrupted")
        || attributes.and_then(|attributes| attributes.get("effect.fiber.interrupted"))
            == Some(&Value::Bool(true))
        || (code == Some("1") && text("message").flatten() == Some("Interrupted"));
    Some(Span {
        name: name.to_owned(),
        duration_ms,
        end_exact: whole.then(|| end.parse().ok()).flatten(),
        end_nanos,
        interrupted,
        failed: tag == Some("Failure") || code == Some("2"),
    })
}

/// The window of `--since`, in nanoseconds since 1970.
struct Window {
    since: i128,
    until: i128,
}

#[derive(Default)]
struct Named {
    durations: Vec<f64>,
    interrupted: u64,
    failed: u64,
}

#[derive(Default)]
struct Summary {
    spans: u64,
    skipped: u64,
    /// Of the ends, in nanoseconds: for the rate.
    ends: Option<(i128, i128)>,
    /// Of the ends, in milliseconds: what is printed.
    printed: Option<(i64, i64)>,
    by_name: HashMap<String, Named>,
}

impl Summary {
    #[allow(clippy::cast_possible_truncation, clippy::cast_precision_loss)]
    fn add(&mut self, line: &str, window: Option<&Window>) {
        if talia_prims::js::trim(line).is_empty() {
            return;
        }
        let Some(span) = span(line) else {
            self.skipped += 1;
            return;
        };
        let nanos = span.end_exact.unwrap_or(span.end_nanos.round() as i128);
        if window.is_some_and(|window| nanos < window.since || nanos >= window.until) {
            return;
        }
        self.spans += 1;
        let millis = match span.end_exact {
            Some(exact) => (exact / 1_000_000) as i64,
            None => (span.end_nanos / 1e6) as i64,
        };
        let widen = |(low, high): (i128, i128)| (low.min(nanos), high.max(nanos));
        self.ends = Some(self.ends.map_or((nanos, nanos), widen));
        let widen = |(low, high): (i64, i64)| (low.min(millis), high.max(millis));
        self.printed = Some(self.printed.map_or((millis, millis), widen));
        let named = self.by_name.entry(span.name).or_default();
        named.durations.push(span.duration_ms);
        named.interrupted += u64::from(span.interrupted);
        named.failed += u64::from(span.failed);
    }
}

/// `Math.round`: halves go up.
fn round(value: f64) -> f64 {
    (value + 0.5).floor()
}

/// `toFixed(1)`: of two equally near, the larger.
fn one_decimal(value: f64) -> String {
    // Only a value ending in .25 or .75 is exactly between two.
    if (value * 4.0).fract() == 0.0 && (value * 2.0).fract() != 0.0 {
        return format!("{:.1}", (value * 10.0 + 0.5).floor() / 10.0);
    }
    format!("{value:.1}")
}

fn milliseconds(value: f64) -> String {
    if round(value) < 1000.0 {
        return format!("{}ms", talia_json::number_to_string(round(value)));
    }
    let seconds = round(value / 100.0) / 10.0;
    format!("{}s", talia_json::number_to_string(seconds))
}

fn skipped_lines(count: u64) -> String {
    if count == 1 {
        "Skipped 1 line that is not a span.".to_owned()
    } else {
        format!("Skipped {count} lines that are not spans.")
    }
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss
)]
fn table(summary: Summary, limit: usize) -> String {
    let (first, last) = summary.ends.unwrap_or_default();
    let minutes = (last - first) as f64 / 6e10;
    let mut names: Vec<(String, Named)> = summary.by_name.into_iter().collect();
    for (_, named) in &mut names {
        named.durations.sort_by(f64::total_cmp);
    }
    names.sort_by(|left, right| {
        let count = right.1.durations.len().cmp(&left.1.durations.len());
        count.then_with(|| locale_compare(&left.0, &right.0))
    });
    let header = [
        "span",
        "count",
        "/min",
        "p50",
        "p90",
        "max",
        "interrupted",
        "failed",
    ];
    let mut rows = vec![header.map(str::to_owned)];
    for (name, named) in names.iter().take(limit) {
        let sorted = &named.durations;
        let at = |part: f64| {
            let index = (part * sorted.len() as f64).ceil() as usize;
            milliseconds(sorted.get(index.saturating_sub(1)).copied().unwrap_or(0.0))
        };
        let rate = if minutes > 0.0 {
            let rate = sorted.len() as f64 / minutes;
            if rate < 0.1 {
                "<0.1".to_owned()
            } else {
                one_decimal(rate)
            }
        } else {
            "-".to_owned()
        };
        rows.push([
            name.clone(),
            sorted.len().to_string(),
            rate,
            at(0.5),
            at(0.9),
            milliseconds(sorted.last().copied().unwrap_or(0.0)),
            named.interrupted.to_string(),
            named.failed.to_string(),
        ]);
    }
    let length = talia_prims::js::utf16_len;
    let width = |column: usize| {
        rows.iter()
            .filter_map(|row| row.get(column))
            .map(|cell| length(cell))
            .max()
            .unwrap_or(0)
    };
    let widths: Vec<usize> = (0..header.len()).map(width).collect();
    let (first, last) = summary.printed.unwrap_or_default();
    let iso = |millis| {
        DateTimeUtc::from_millis(millis)
            .unwrap_or_default()
            .format_iso()
    };
    let shown = one_decimal(minutes);
    let shown = shown.strip_suffix(".0").unwrap_or(&shown);
    let mut out = vec![format!(
        "{} {} ended from {} to {} ({shown} min).",
        summary.spans,
        if summary.spans == 1 { "span" } else { "spans" },
        iso(first),
        iso(last)
    )];
    if summary.skipped > 0 {
        out.push(skipped_lines(summary.skipped));
    }
    out.push(String::new());
    for row in &rows {
        let cells: Vec<String> = row
            .iter()
            .zip(&widths)
            .enumerate()
            .map(|(column, (cell, width))| {
                let padding = " ".repeat(width.saturating_sub(length(cell)));
                if column == 0 {
                    format!("{cell}{padding}")
                } else {
                    format!("{padding}{cell}")
                }
            })
            .collect();
        out.push(cells.join("  "));
    }
    let hidden = names.len().saturating_sub(limit);
    if hidden > 0 {
        let what = if hidden == 1 {
            "span name"
        } else {
            "span names"
        };
        out.push(String::new());
        out.push(format!("{hidden} more {what}. Use --limit to show more."));
    }
    out.join("\n")
}

/// Adds the lines of one file. `false` when there is none.
fn read(path: &Path, mut line: impl FnMut(&str)) -> std::io::Result<bool> {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error),
    };
    for bytes in BufReader::new(file).split(b'\n') {
        let bytes = bytes?;
        let text = String::from_utf8_lossy(&bytes);
        line(text.strip_suffix('\r').unwrap_or(&text));
    }
    Ok(true)
}

pub(crate) fn run(line: &Line, around: &Around) -> Result<(), Failure> {
    let base_dir = server::data_dir(around, line.get("base-dir"))?;
    let trace = base_dir.join("userdata/logs/server.trace.ndjson");
    let window = line.get("since").and_then(duration).map(|since| {
        let now = i128::from(around.env.clock.now_millis());
        #[allow(clippy::cast_possible_truncation)]
        let length = (since.as_millis() * 1e6) as i128;
        Window {
            since: (now * 1_000_000).saturating_sub(length),
            until: (now + 1) * 1_000_000,
        }
    });
    let limit = line
        .get("limit")
        .and_then(|limit| talia_prims::js::trim(limit).parse().ok())
        .unwrap_or(DEFAULT_LIMIT);

    let mut summary = Summary::default();
    let mut read_any = false;
    let mut failures = Vec::new();
    let older = (1..=OLDER_FILES).rev().map(|number| {
        let mut path = trace.clone().into_os_string();
        path.push(format!(".{number}"));
        PathBuf::from(path)
    });
    for path in older.chain([trace.clone()]) {
        match read(&path, |text| summary.add(text, window.as_ref())) {
            Ok(found) => read_any |= found,
            Err(error) => failures.push(format!(
                "Failed to read local trace file {}: {error}",
                path.display()
            )),
        }
    }
    if summary.spans == 0 && !read_any && !failures.is_empty() {
        return Err(Failure::new(failures.swap_remove(0)));
    }
    for failure in failures {
        crate::complain(&failure);
    }
    crate::print(&if summary.spans == 0 {
        let within = if window.is_some() {
            " in that window"
        } else {
            ""
        };
        let skipped = match summary.skipped {
            0 => String::new(),
            count => format!(" {}", skipped_lines(count)),
        };
        format!(
            "No spans found in {} or its rotated files{within}.{skipped}",
            trace.display()
        )
    } else {
        table(summary, limit)
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_are_rounded_as_javascript_rounds_them() {
        assert_eq!(one_decimal(0.25), "0.3");
        assert_eq!(one_decimal(1.75), "1.8");
        assert_eq!(one_decimal(2.0), "2.0");
        assert_eq!(milliseconds(2.5), "3ms");
        assert_eq!(milliseconds(999.5), "1s");
        assert_eq!(milliseconds(1250.0), "1.3s");
    }
}
