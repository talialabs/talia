//! `server.getTraceDiagnostics`: what the server's trace files say
//! (`apps/server/src/diagnostics/TraceDiagnostics.ts`). `talia-server` writes
//! one record for each call of a client into them.

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{self, BufRead as _, BufReader};
use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};
use talia_prims::DateTimeUtc;

/// `config.ts`, `traceMaxFiles`.
pub(crate) const FILES: u32 = 10;
const SLOW_MS: f64 = 1000.0;
const TOP: usize = 10;
const RECENT: usize = 20;
/// The last millisecond a JavaScript date holds.
const MAX_DATE_MILLIS: i128 = 8_640_000_000_000_000;

fn none() -> Value {
    json!({"_tag": "None"})
}

fn some(value: impl Into<Value>) -> Value {
    json!({"_tag": "Some", "value": value.into()})
}

fn date(millis: i64) -> Value {
    json!(DateTimeUtc::from_millis(millis))
}

/// A string with something in it.
fn text(value: Option<&Value>) -> Option<&str> {
    value?.as_str().filter(|text| !text.trim().is_empty())
}

/// The milliseconds of a time in nanoseconds, if a date can hold them.
fn millis(value: Option<&Value>) -> Option<i64> {
    let nanos: i128 = text(value)?.trim().parse().ok()?;
    let millis = nanos / 1_000_000;
    let millis = (millis.abs() <= MAX_DATE_MILLIS).then_some(millis)?;
    let millis = i64::try_from(millis).ok()?;
    DateTimeUtc::from_millis(millis).map(|_| millis)
}

/// A list of the `limit` first in an order, which keeps ties as they came.
struct Bounded<T> {
    items: Vec<(T, Value)>,
    limit: usize,
}

impl<T: PartialOrd + Copy> Bounded<T> {
    fn new(limit: usize) -> Self {
        Self {
            items: Vec::new(),
            limit,
        }
    }

    /// Keeps `item` if it is among the greatest by `rank`.
    fn insert(&mut self, rank: T, item: impl FnOnce() -> Value) {
        let at = self.items.partition_point(|(other, _)| *other >= rank);
        if at < self.limit {
            self.items.insert(at, (rank, item()));
            self.items.truncate(self.limit);
        }
    }

    fn into_values(self) -> Vec<Value> {
        self.items.into_iter().map(|(_, value)| value).collect()
    }
}

#[derive(Default)]
struct Span {
    count: u64,
    failures: u64,
    total: f64,
    max: f64,
}

struct Failure {
    name: String,
    cause: String,
    count: u64,
    last_seen: i64,
    trace_id: String,
    span_id: String,
}

/// What the records read so far add up to.
struct Summary {
    streams: HashSet<&'static str>,
    parse_errors: u64,
    records: u64,
    failure_count: u64,
    interrupted: u64,
    slow: u64,
    first: Option<i64>,
    last: Option<i64>,
    /// In the order first met, as the maps of JavaScript are.
    spans: Vec<(String, Span)>,
    span_at: HashMap<String, usize>,
    failures: Vec<Failure>,
    failure_at: HashMap<(String, String), usize>,
    latest_failures: Bounded<i64>,
    slowest: Bounded<f64>,
    logs: Bounded<i64>,
    levels: Map<String, Value>,
}

impl Summary {
    fn new() -> Self {
        let streams = talia_contracts::METHODS
            .iter()
            .chain(talia_contracts::ADDED_METHODS)
            .filter(|method| method.stream)
            .map(|method| method.method)
            .collect();
        Self {
            streams,
            parse_errors: 0,
            records: 0,
            failure_count: 0,
            interrupted: 0,
            slow: 0,
            first: None,
            last: None,
            spans: Vec::new(),
            span_at: HashMap::new(),
            failures: Vec::new(),
            failure_at: HashMap::new(),
            latest_failures: Bounded::new(RECENT),
            slowest: Bounded::new(TOP),
            logs: Bounded::new(RECENT),
            levels: Map::new(),
        }
    }

    fn line(&mut self, line: &str) {
        if line.trim().is_empty() {
            return;
        }
        if self.record(line).is_none() {
            self.parse_errors += 1;
        }
    }

    /// `None` for a line that is no record.
    fn record(&mut self, line: &str) -> Option<()> {
        let record: Value = serde_json::from_str(line).ok()?;
        let name = text(record.get("name"))?;
        let trace_id = text(record.get("traceId"))?;
        let span_id = text(record.get("spanId"))?;
        let duration = record.get("durationMs").and_then(Value::as_f64)?;
        let ended = millis(record.get("endTimeUnixNano"))?;

        self.records += 1;
        if let Some(started) = millis(record.get("startTimeUnixNano")) {
            self.first = Some(self.first.map_or(started, |first| first.min(started)));
        }
        self.last = Some(self.last.map_or(ended, |last| last.max(ended)));

        let exit = record.get("exit");
        let exit_tag = text(exit.and_then(|exit| exit.get("_tag")));
        let status = |field| record.get("status").and_then(|status| status.get(field));
        let code = status("code").and_then(Value::as_str);
        let attribute = |key| record.get("attributes").and_then(|all| all.get(key));
        let failed = exit_tag == Some("Failure") || code == Some("2");
        let interrupted = exit_tag == Some("Interrupted")
            || attribute("effect.fiber.interrupted") == Some(&Value::Bool(true))
            || (code == Some("1")
                && status("message").and_then(Value::as_str) == Some("Interrupted"));
        self.failure_count += u64::from(failed);
        self.interrupted += u64::from(interrupted);

        let at = *self.span_at.entry(name.to_owned()).or_insert_with(|| {
            self.spans.push((name.to_owned(), Span::default()));
            self.spans.len() - 1
        });
        let span = &mut self.spans[at].1;
        span.count += 1;
        span.total += duration;
        span.max = span.max.max(duration);
        span.failures += u64::from(failed);

        let occurrence = || {
            json!({
                "name": name, "durationMs": duration, "endedAt": date(ended),
                "traceId": trace_id, "spanId": span_id,
            })
        };
        // A subscription's span lasts until the client leaves it: not latency.
        let method = text(attribute("rpc.method")).unwrap_or("");
        if !(interrupted && self.streams.contains(method)) {
            self.slow += u64::from(duration >= SLOW_MS);
            self.slowest.insert(duration, occurrence);
        }
        if failed {
            let cause = match exit_tag {
                Some("Failure") => text(exit.and_then(|exit| exit.get("cause"))),
                _ => text(status("message")),
            };
            let cause = cause.map_or("Failure", str::trim);
            self.latest_failures.insert(ended, || {
                json!({
                    "name": name, "cause": cause, "durationMs": duration,
                    "endedAt": date(ended), "traceId": trace_id, "spanId": span_id,
                })
            });
            self.failure(name, cause, ended, trace_id, span_id);
        }
        for event in record
            .get("events")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            self.event(name, event, ended, trace_id, span_id);
        }
        Some(())
    }

    fn failure(&mut self, name: &str, cause: &str, ended: i64, trace_id: &str, span_id: &str) {
        let key = (name.to_owned(), cause.to_owned());
        let at = *self.failure_at.entry(key).or_insert_with(|| {
            self.failures.push(Failure {
                name: name.to_owned(),
                cause: cause.to_owned(),
                count: 0,
                last_seen: i64::MIN,
                trace_id: String::new(),
                span_id: String::new(),
            });
            self.failures.len() - 1
        });
        let failure = &mut self.failures[at];
        failure.count += 1;
        if ended > failure.last_seen {
            failure.last_seen = ended;
            trace_id.clone_into(&mut failure.trace_id);
            span_id.clone_into(&mut failure.span_id);
        }
    }

    /// Counts a log line of a span, and keeps the warnings and errors.
    fn event(&mut self, span: &str, event: &Value, ended: i64, trace_id: &str, span_id: &str) {
        let attributes = event.get("attributes");
        let Some(level) = text(attributes.and_then(|all| all.get("effect.logLevel"))) else {
            return;
        };
        let count = self.levels.get(level).and_then(Value::as_u64).unwrap_or(0);
        self.levels.insert(level.to_owned(), json!(count + 1));
        let lower = level.to_lowercase();
        if !["warning", "warn", "error", "fatal"].contains(&lower.as_str()) {
            return;
        }
        let seen = millis(event.get("timeUnixNano")).unwrap_or(ended);
        let message = text(event.get("name")).map_or("Log event", str::trim);
        self.logs.insert(seen, || {
            json!({
                "spanName": span, "level": level, "message": message, "seenAt": date(seen),
                "traceId": trace_id, "spanId": span_id,
            })
        });
    }

    fn finish(mut self, head: Head<'_>, partial: bool, error: Option<Value>) -> Value {
        self.spans.sort_by(|(_, left), (_, right)| {
            (right.count.cmp(&left.count)).then(right.max.total_cmp(&left.max))
        });
        self.failures.sort_by(|left, right| {
            (right.count.cmp(&left.count)).then(right.last_seen.cmp(&left.last_seen))
        });
        let top: Vec<Value> = self
            .spans
            .iter()
            .take(TOP)
            .map(|(name, span)| {
                json!({
                    "name": name, "count": span.count, "failureCount": span.failures,
                    "totalDurationMs": span.total,
                    "averageDurationMs": span.total / span.count as f64,
                    "maxDurationMs": span.max,
                })
            })
            .collect();
        let common: Vec<Value> = self
            .failures
            .iter()
            .take(TOP)
            .map(|failure| {
                json!({
                    "name": failure.name, "cause": failure.cause, "count": failure.count,
                    "lastSeenAt": date(failure.last_seen),
                    "traceId": failure.trace_id, "spanId": failure.span_id,
                })
            })
            .collect();
        let optional = |time: Option<i64>| time.map_or_else(none, |time| some(date(time)));
        json!({
            "traceFilePath": head.file.to_string_lossy(),
            "scannedFilePaths": head.scanned,
            "readAt": head.read_at,
            "recordCount": self.records,
            "parseErrorCount": self.parse_errors,
            "firstSpanAt": optional(self.first),
            "lastSpanAt": optional(self.last),
            "failureCount": self.failure_count,
            "interruptionCount": self.interrupted,
            "slowSpanThresholdMs": 1000,
            "slowSpanCount": self.slow,
            "logLevelCounts": self.levels,
            "topSpansByCount": top,
            "slowestSpans": self.slowest.into_values(),
            "commonFailures": common,
            "latestFailures": self.latest_failures.into_values(),
            "latestWarningAndErrorLogs": self.logs.into_values(),
            "partialFailure": if partial { some(true) } else { none() },
            "error": error.map_or_else(none, some),
        })
    }
}

/// What the answer says of the files themselves.
struct Head<'a> {
    file: &'a Path,
    scanned: Vec<String>,
    read_at: Value,
}

/// The backups, oldest first, and then the file itself.
fn rotated(file: &Path, backups: u32) -> Vec<PathBuf> {
    let backup = |number: u32| {
        let mut name = file.as_os_str().to_owned();
        name.push(format!(".{number}"));
        PathBuf::from(name)
    };
    let backups = (1..=backups).rev().map(backup);
    backups.chain([file.to_owned()]).collect()
}

/// Hands each line of `path` to `summary`; `false` if there is no such file.
fn scan(path: &Path, summary: &mut Summary) -> io::Result<bool> {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error),
    };
    let mut file = BufReader::new(file);
    let mut line = Vec::new();
    loop {
        line.clear();
        if file.read_until(b'\n', &mut line)? == 0 {
            return Ok(true);
        }
        summary.line(&String::from_utf8_lossy(&line));
    }
}

/// What `file` and its `backups` hold, as the diagnostics page reads it.
pub(crate) fn read(file: &Path, backups: u32, read_at: Value) -> Value {
    let paths = rotated(file, backups);
    let mut summary = Summary::new();
    let (mut found, mut unread) = (false, None);
    for path in &paths {
        match scan(path, &mut summary) {
            Ok(there) => found |= there,
            Err(error) => {
                let path = path.display();
                tracing::warn!(%path, %error, "could not read a trace file");
                unread.get_or_insert_with(|| {
                    json!({
                        "kind": "trace-file-read-failed",
                        "message": format!("Failed to read local trace file '{path}'."),
                    })
                });
            }
        }
    }
    let head = Head {
        file,
        scanned: paths
            .iter()
            .map(|path| path.to_string_lossy().into_owned())
            .collect(),
        read_at,
    };
    if found {
        let partial = unread.is_some();
        return summary.finish(head, partial, unread);
    }
    let missing = json!({
        "kind": "trace-file-not-found",
        "message": "No local trace files were found.",
    });
    Summary::new().finish(head, false, unread.or(Some(missing)))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `tests/upstream/make-traces.mjs`: upstream's answers for the same files.
    #[test]
    fn the_files_add_up_as_upstream_adds_them() {
        let recorded: Value =
            serde_json::from_str(include_str!("../tests/upstream/expected/traces.json")).unwrap();
        let files = [
            (
                "server.trace.ndjson",
                include_str!("../tests/upstream/traces/server.trace.ndjson"),
            ),
            (
                "server.trace.ndjson.1",
                include_str!("../tests/upstream/traces/server.trace.ndjson.1"),
            ),
            (
                "server.trace.ndjson.2",
                include_str!("../tests/upstream/traces/server.trace.ndjson.2"),
            ),
        ];
        // What stands where the recording's folder had it.
        let cases: [(&str, bool, Option<&str>); 4] = [
            ("files", true, None),
            ("one unreadable", true, Some("server.trace.ndjson.3")),
            ("only unreadable", false, Some("server.trace.ndjson")),
            ("none", false, None),
        ];
        for (case, written, folder) in cases {
            let dir = tempfile::tempdir().unwrap();
            if written {
                for (name, lines) in files {
                    std::fs::write(dir.path().join(name), lines).unwrap();
                }
            }
            if let Some(folder) = folder {
                std::fs::create_dir(dir.path().join(folder)).unwrap();
            }
            let file = dir.path().join("server.trace.ndjson");
            let read_at = date(1_780_000_000_000);
            let ours = talia_json::stringify(&read(&file, 3, read_at));
            let ours = ours.replace(dir.path().to_str().unwrap(), "$DIR");
            assert_eq!(ours, talia_json::stringify(&recorded[case]), "{case}");
        }
    }
}
