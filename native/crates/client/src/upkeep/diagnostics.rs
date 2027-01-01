//! What the server says of its processes and traces, and how the figures are written
//! (`DiagnosticsSettings.tsx` and its `.logic.ts`, `ResourceTelemetryDiagnostics.logic.ts`,
//! `formatBytes.ts`). Held against the web app's own code (`tests/upstream/diagnostics.mjs`).

use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer};
use serde_json::{Value, json};

use crate::attached;
use crate::issues::ago;
use crate::own_words;
use crate::time::{Millis, millis};

pub const PROCESSES: &str = "server.getProcessDiagnostics";
pub const TRACES: &str = "server.getTraceDiagnostics";
/// The history of the older monitor, shown when the native one is not there.
pub const PROCESS_HISTORY: &str = "server.getProcessResourceHistory";
pub const SIGNAL: &str = "server.signalProcess";

/// The periods of a history and the width of a bar in each, of the native monitor.
pub const WINDOWS: [(u64, u64); 4] = [
    (5 * 60_000, 15_000),
    (15 * 60_000, 30_000),
    (30 * 60_000, 60_000),
    (60 * 60_000, 2 * 60_000),
];
/// The older monitor's own.
pub const OLD_WINDOWS: [(u64, u64); 4] = [
    (5 * 60_000, 30_000),
    (15 * 60_000, 60_000),
    (30 * 60_000, 2 * 60_000),
    (60 * 60_000, 5 * 60_000),
];

/// An `Option` as the server writes it: `{"_tag": "Some", "value": …}`.
pub(crate) fn tagged<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: DeserializeOwned,
{
    let value = Value::deserialize(deserializer)?;
    if value["_tag"] != "Some" {
        return Ok(None);
    }
    serde_json::from_value(value["value"].clone())
        .map(Some)
        .map_err(serde::de::Error::custom)
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct Failed {
    pub message: String,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Process {
    pub pid: u32,
    pub start_time_ms: u64,
    pub cpu_percent: f64,
    pub rss_bytes: u64,
    pub command: String,
    pub name: Option<String>,
    pub depth: u32,
    pub child_pids: Vec<u32>,
}

impl Process {
    #[must_use]
    pub fn title(&self) -> String {
        process_name(&self.command, self.name.as_deref())
    }

    /// What it is, as the web app's tooltip says.
    #[must_use]
    pub fn kind(&self) -> &'static str {
        if self.depth > 0 {
            return "Subprocess";
        }
        let agent = self
            .command
            .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
            .any(|word| {
                ["codex", "claude", "opencode", "cursor"]
                    .iter()
                    .any(|agent| word.eq_ignore_ascii_case(agent))
            });
        if agent { "Agent" } else { "Process" }
    }
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Processes {
    pub server_pid: u32,
    pub read_at: String,
    pub process_count: u64,
    pub total_rss_bytes: u64,
    pub total_cpu_percent: f64,
    pub processes: Vec<Process>,
    #[serde(deserialize_with = "tagged")]
    pub error: Option<Failed>,
}

impl Processes {
    /// The totals are not zero but unknown: the monitor failed and named no process.
    #[must_use]
    pub fn unmeasured(&self) -> bool {
        self.error.is_some() && self.processes.is_empty()
    }

    /// The rows that show when these processes are folded.
    #[must_use]
    pub fn visible(&self, folded: impl Fn(u32) -> bool) -> Vec<&Process> {
        let mut shown = Vec::new();
        let mut below: Option<u32> = None;
        for process in &self.processes {
            if let Some(depth) = below {
                if process.depth > depth {
                    continue;
                }
                below = None;
            }
            shown.push(process);
            if folded(process.pid) {
                below = Some(process.depth);
            }
        }
        shown
    }
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct SpanSummary {
    pub name: String,
    pub count: u64,
    pub failure_count: u64,
    pub average_duration_ms: f64,
    pub max_duration_ms: f64,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Occurrence {
    pub name: String,
    pub duration_ms: f64,
    pub ended_at: String,
    pub trace_id: String,
    pub span_id: String,
    /// Of a failure.
    pub cause: String,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct CommonFailure {
    pub name: String,
    pub cause: String,
    pub count: u64,
    pub last_seen_at: String,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct LogEvent {
    pub span_name: String,
    pub level: String,
    pub message: String,
    pub seen_at: String,
    pub trace_id: String,
    pub span_id: String,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Traces {
    pub read_at: String,
    pub record_count: u64,
    pub parse_error_count: u64,
    pub failure_count: u64,
    pub slow_span_threshold_ms: f64,
    pub slow_span_count: u64,
    pub top_spans_by_count: Vec<SpanSummary>,
    pub slowest_spans: Vec<Occurrence>,
    pub common_failures: Vec<CommonFailure>,
    pub latest_failures: Vec<Occurrence>,
    pub latest_warning_and_error_logs: Vec<LogEvent>,
    #[serde(deserialize_with = "tagged")]
    pub partial_failure: Option<bool>,
    #[serde(deserialize_with = "tagged")]
    pub error: Option<Failed>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct OldBucket {
    pub started_at: String,
    pub avg_cpu_percent: f64,
    pub max_cpu_percent: f64,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct OldProcess {
    pub process_key: String,
    pub pid: u32,
    pub command: String,
    pub name: Option<String>,
    pub depth: u32,
    pub is_server_root: bool,
    pub current_cpu_percent: f64,
    pub avg_cpu_percent: f64,
    pub max_cpu_percent: f64,
    pub cpu_seconds_approx: f64,
    pub max_rss_bytes: u64,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct OldHistory {
    pub read_at: String,
    pub sample_interval_ms: u64,
    pub retained_sample_count: u64,
    pub total_cpu_seconds_approx: f64,
    pub buckets: Vec<OldBucket>,
    pub top_processes: Vec<OldProcess>,
    #[serde(deserialize_with = "tagged")]
    pub error: Option<Failed>,
}

impl OldHistory {
    #[must_use]
    pub fn unmeasured(&self) -> bool {
        self.error.is_some() && self.top_processes.is_empty()
    }

    /// How far each row stands to the right: the root at 0, what is under it from 1.
    #[must_use]
    pub fn indents(&self) -> Vec<u32> {
        let shallowest = self
            .top_processes
            .iter()
            .filter(|process| !process.is_server_root)
            .map(|process| process.depth)
            .min();
        self.top_processes
            .iter()
            .map(|process| match shallowest {
                Some(shallowest) if !process.is_server_root => {
                    (process.depth.saturating_sub(shallowest) + 1).max(1)
                }
                _ => 0,
            })
            .collect()
    }
}

/// The payload of a history, of one of `windows`.
#[must_use]
pub fn window(windows: &[(u64, u64); 4], window_ms: u64) -> Value {
    let (window_ms, bucket_ms) = windows
        .iter()
        .copied()
        .find(|one| one.0 == window_ms)
        .unwrap_or(windows[1]);
    json!({"windowMs": window_ms, "bucketMs": bucket_ms})
}

/// The payload of [`SIGNAL`].
#[must_use]
pub fn signal(pid: u32, start_time_ms: u64, signal: &str) -> Value {
    json!({"pid": pid, "startTimeMs": start_time_ms, "signal": signal})
}

/// What the answer to a signal says was wrong, if it was not sent.
#[must_use]
pub fn not_signaled(answer: &Value) -> Option<Option<String>> {
    if answer["signaled"] == true {
        return None;
    }
    let message = &answer["message"];
    Some(
        (message["_tag"] == "Some")
            .then(|| {
                message["value"]
                    .as_str()
                    .map(|why| own_words::said(why).into_owned())
            })
            .flatten(),
    )
}

/// A process that went before the signal reached it.
#[must_use]
pub fn already_exited(message: Option<&str>) -> bool {
    message.is_some_and(|message| message.contains("not a live descendant"))
}

/// `value.toFixed(digits)` of a number that is not negative: a tie of the exact value goes up.
#[must_use]
pub fn to_fixed(value: f64, digits: usize) -> String {
    let exact = format!("{value:.60}");
    let cut = exact.find('.').map_or(exact.len(), |point| {
        point + if digits == 0 { 0 } else { digits + 1 }
    });
    let rest = &exact[cut..];
    let next = rest.trim_start_matches('.').as_bytes().first();
    let tie = next == Some(&b'5') && rest.trim_start_matches('.')[1..].bytes().all(|b| b == b'0');
    let value = if tie { value.next_up() } else { value };
    format!("{value:.digits$}")
}

/// `Number(value.toFixed(digits))`.
fn rounded(value: f64, digits: usize) -> f64 {
    to_fixed(value, digits).parse().unwrap_or(value)
}

/// `Math.round`.
fn half_up(value: f64) -> f64 {
    (value + 0.5).floor()
}

/// Two digits, or none when it is a whole number.
fn short(value: f64, digits: usize) -> String {
    let digits = if value.fract() == 0.0 { 0 } else { digits };
    to_fixed(value, digits)
}

/// `formatBytes`.
#[must_use]
pub fn bytes(value: f64) -> String {
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a size or a rate is not negative"
    )]
    let whole = half_up(value).max(0.0) as u64;
    attached::bytes(whole)
}

#[must_use]
pub fn rate(value: f64) -> String {
    format!("{}/s", bytes(value))
}

#[must_use]
pub fn cpu_percent(value: f64) -> String {
    to_fixed(rounded(value, 1), 1)
}

/// `formatDiagnosticsDuration`.
#[must_use]
pub fn duration(value: f64) -> String {
    let milliseconds = half_up(value);
    if milliseconds < 1_000.0 {
        return format!("{} ms", to_fixed(milliseconds, 0));
    }
    let digits = if value >= 10_000.0 { 1 } else { 2 };
    format!("{} s", short(rounded(value / 1_000.0, digits), digits))
}

/// `formatDurationSeconds`.
#[must_use]
pub fn seconds(value: f64) -> String {
    short(rounded(value, 2), 2)
}

/// `formatDurationMicros`.
#[must_use]
pub fn micros(value: f64) -> String {
    if half_up(value) < 1_000.0 {
        return format!("{} µs", to_fixed(half_up(value), 0));
    }
    let milliseconds = value / 1_000.0;
    if rounded(milliseconds, 2) < 1_000.0 {
        return format!("{} ms", seconds(milliseconds));
    }
    format!("{} s", seconds(value / 1_000_000.0))
}

/// `formatCpuTime`, of seconds.
#[must_use]
pub fn cpu_time(value: f64) -> String {
    let digits = if value >= 10.0 { 1 } else { 2 };
    let as_seconds = rounded(value, digits);
    if as_seconds < 60.0 {
        return format!("{}s", short(as_seconds, digits));
    }
    let minutes = value / 60.0;
    let digits = if minutes >= 10.0 { 1 } else { 2 };
    let as_minutes = rounded(minutes, digits);
    if as_minutes < 60.0 {
        return format!("{}m", short(as_minutes, digits));
    }
    format!("{}h", short(rounded(value / 3_600.0, 2), 2))
}

/// `5m`, `1h`.
#[must_use]
pub fn window_label(window_ms: u64) -> String {
    #[expect(clippy::cast_precision_loss, reason = "a period of minutes")]
    let minutes = half_up(window_ms as f64 / 60_000.0);
    if minutes < 60.0 {
        format!("{minutes}m")
    } else {
        format!("{}h", half_up(minutes / 60.0))
    }
}

/// `formatSamplingStatus`.
#[must_use]
pub fn sampling(interval_ms: u64) -> String {
    if interval_ms == 0 {
        return "Sampling on demand".to_owned();
    }
    if interval_ms < 1_000 {
        return format!("Sampling every {interval_ms} ms");
    }
    // `toLocaleString` rounds the figure as it is written: 2.05 is 2.1, unlike `toFixed`.
    let tenths = interval_ms.saturating_add(50) / 100;
    let words = match tenths % 10 {
        0 => format!("{}", tenths / 10),
        rest => format!("{}.{rest}", tenths / 10),
    };
    let unit = if interval_ms == 1_000 {
        "second"
    } else {
        "seconds"
    };
    format!("Sampling every {words} {unit}")
}

/// `formatProcessName`: the name, else the program of the command.
#[must_use]
pub fn process_name(command: &str, name: Option<&str>) -> String {
    if let Some(name) = name.filter(|name| !name.is_empty()) {
        return name.to_owned();
    }
    let Some(first) = command.split_whitespace().next() else {
        return command.to_owned();
    };
    let normalized = first.strip_prefix(['"', '\'']).unwrap_or(first);
    let normalized = normalized.strip_suffix(['"', '\'']).unwrap_or(normalized);
    normalized
        .split(['\\', '/'])
        .rfind(|segment| !segment.is_empty())
        .unwrap_or(normalized)
        .to_owned()
}

/// `formatShortProcessName`: at most 42 characters.
#[must_use]
pub fn short_process_name(command: &str, name: Option<&str>) -> String {
    let name = process_name(command, name);
    if name.encode_utf16().count() <= 42 {
        return name;
    }
    let mut units = 0;
    let end = name.char_indices().find_map(|(at, one)| {
        units += one.len_utf16();
        (units > 39).then_some(at)
    });
    format!("{}...", &name[..end.unwrap_or(name.len())])
}

/// The height of a bar of a history, of 100.
#[must_use]
pub fn bar(value: f64, max: f64, at_least: f64) -> f64 {
    if value <= 0.0 {
        return 0.0;
    }
    (value / max.max(1.0) * 100.0).max(at_least)
}

/// `Checked 5m ago`, or that it is being asked.
#[must_use]
pub fn checked(read_at: Option<&str>, now: Millis) -> String {
    match read_at {
        None => "Checking".to_owned(),
        Some(read_at) if millis(read_at).is_none() => "Checked unavailable".to_owned(),
        Some(read_at) => format!("Checked {}", ago(read_at, now)),
    }
}

/// A trace id that is too long for its cell keeps its ends.
#[must_use]
pub fn short_trace(id: &str) -> String {
    let count = id.chars().count();
    if count <= 32 {
        return id.to_owned();
    }
    let head: String = id.chars().take(18).collect();
    let tail: String = id.chars().skip(count - 10).collect();
    format!("{head}...{tail}")
}

/// Something that was asked: what came, why it failed, and whether an answer is awaited.
pub struct Query<T> {
    pub data: Option<T>,
    pub error: Option<String>,
    pub pending: bool,
    /// Counts the askings: only the last one's answer is taken.
    asked: u64,
}

impl<T> Default for Query<T> {
    fn default() -> Self {
        Self {
            data: None,
            error: None,
            pending: false,
            asked: 0,
        }
    }
}

impl<T: DeserializeOwned> Query<T> {
    /// One more asking; the number its answer is to be given with.
    pub fn start(&mut self) -> u64 {
        self.asked += 1;
        self.pending = true;
        self.asked
    }

    pub fn answer(&mut self, number: u64, answer: Result<Value, String>) {
        if number != self.asked {
            return;
        }
        self.pending = false;
        match answer {
            Ok(value) => match serde_json::from_value(value) {
                Ok(data) => {
                    self.data = Some(data);
                    self.error = None;
                }
                Err(error) => self.error = Some(error.to_string()),
            },
            Err(why) => self.error = Some(why),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What the web app's own code says (`tests/upstream/diagnostics.mjs`).
    #[test]
    fn figures_names_trees_and_background_activity_are_the_web_app_s() {
        use super::super::background::{self, Activity, Interval, Pause, Profile};
        use super::super::telemetry;

        let text = include_str!("../../tests/upstream/expected/diagnostics.json");
        let all: Value = serde_json::from_str(text).unwrap();
        let pairs =
            |key: &str| -> Vec<(f64, String)> { serde_json::from_value(all[key].clone()).unwrap() };
        let check = |key: &str, format: &dyn Fn(f64) -> String| {
            for (value, words) in pairs(key) {
                assert_eq!(format(value), words, "{key} {value}");
            }
        };
        check("bytes", &bytes);
        check("durations", &duration);
        check("percents", &cpu_percent);
        check("cpuTimes", &cpu_time);
        check("micros", &micros);
        check("seconds", &seconds);
        #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        {
            check("windows", &|value| window_label(value as u64));
            check("sampling", &|value| sampling(value as u64));
        }
        for row in all["names"].as_array().unwrap() {
            let command = row[0].as_str().unwrap();
            let name = row[1].as_str();
            assert_eq!(process_name(command, name), row[2], "{command}");
            assert_eq!(short_process_name(command, name), row[3], "{command}");
        }
        let tree: Vec<telemetry::Process> = all["tree"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| {
                serde_json::from_value(json!({
                    "identity": {"pid": row[0], "startTimeMs": row[0]},
                    "ppid": row[1], "depth": row[2],
                }))
                .unwrap()
            })
            .collect();
        for fold in all["folds"].as_array().unwrap() {
            let folded = fold[0]
                .as_array()
                .unwrap()
                .iter()
                .map(|pid| {
                    let pid = u32::try_from(pid.as_u64().unwrap()).unwrap();
                    telemetry::Identity {
                        pid,
                        start_time_ms: u64::from(pid),
                    }
                })
                .collect();
            let shown: Vec<u32> = telemetry::visible(&tree, &folded)
                .iter()
                .map(|one| one.identity.pid)
                .collect();
            assert_eq!(json!(shown), fold[1], "{fold}");
        }
        for case in all["background"].as_array().unwrap() {
            let settings = &case["settings"];
            let read = Activity::read(settings);
            let resolved = &case["resolved"];
            assert_eq!(read.profile.word(), resolved["profile"], "{settings}");
            for (interval, key) in Interval::ALL.into_iter().zip([
                "automaticGitFetchInterval",
                "providerHealthRefreshInterval",
                "hostPowerMonitorActiveInterval",
                "hostPowerMonitorIdleInterval",
            ]) {
                let seconds = resolved[key].as_u64().unwrap() / 1_000;
                assert_eq!(read.seconds(interval), seconds, "{key} {settings}");
            }
            for pause in Pause::ALL {
                assert_eq!(read.pauses(pause), resolved[pause.key()], "{settings}");
            }
            assert_eq!(background::row(settings).0, case["option"], "{settings}");
            let own = |patch: Value| patch["patch"]["backgroundActivity"].clone();
            let health = Interval::ProviderHealth;
            assert_eq!(
                own(background::reset_interval(settings, health)),
                case["healthReset"],
                "{settings}"
            );
            assert_eq!(
                json!(background::default_seconds(settings, health)),
                case["healthDefault"],
                "{settings}"
            );
            for policy in case["policies"].as_array().unwrap() {
                let profile = Profile::read(policy[0].as_str().unwrap()).unwrap();
                assert_eq!(
                    own(background::choose_policy(settings, profile)),
                    policy[1],
                    "{settings}"
                );
            }
            for change in case["changes"].as_array().unwrap() {
                let key = change[0].as_str().unwrap();
                let patch = if let Some(on) = change[1].as_bool() {
                    let pause = Pause::ALL.into_iter().find(|one| one.key() == key).unwrap();
                    background::set_pause(settings, pause, on)
                } else {
                    let interval = if key == "automaticGitFetchInterval" {
                        Interval::GitFetch
                    } else {
                        Interval::ProviderHealth
                    };
                    let seconds = change[1].as_u64().unwrap() / 1_000;
                    background::set_interval(settings, interval, seconds)
                };
                assert_eq!(own(patch), change[2], "{key} {settings}");
            }
        }
    }

    #[test]
    fn an_option_is_read_as_the_server_writes_it() {
        let read: Processes = serde_json::from_value(json!({
            "serverPid": 7, "error": {"_tag": "Some", "value": {"message": "no /proc"}},
        }))
        .unwrap();
        assert!(read.unmeasured());
        assert_eq!(read.error.unwrap().message, "no /proc");
        let read: Processes = serde_json::from_value(json!({"error": {"_tag": "None"}})).unwrap();
        assert!(!read.unmeasured());
    }

    #[test]
    fn a_folded_process_hides_what_is_under_it() {
        let row = |pid, depth| Process {
            pid,
            depth,
            ..Process::default()
        };
        let all = Processes {
            processes: vec![row(1, 0), row(2, 1), row(3, 2), row(4, 1), row(5, 0)],
            ..Processes::default()
        };
        let pids = |folded: u32| {
            all.visible(|pid| pid == folded)
                .iter()
                .map(|one| one.pid)
                .collect::<Vec<_>>()
        };
        assert_eq!(pids(2), [1, 2, 4, 5]);
        assert_eq!(pids(1), [1, 5]);
    }

    #[test]
    fn a_signal_that_was_not_sent_says_why() {
        assert_eq!(not_signaled(&json!({"signaled": true})), None);
        let answer = json!({"signaled": false, "message": {"_tag": "Some", "value": "gone"}});
        assert_eq!(not_signaled(&answer), Some(Some("gone".to_owned())));
        let own = "Refusing to signal the T3 server process.";
        let answer = json!({"signaled": false, "message": {"_tag": "Some", "value": own}});
        let why = "Refusing to signal the talia server process.";
        assert_eq!(not_signaled(&answer), Some(Some(why.to_owned())));
        let answer = json!({"signaled": false, "message": {"_tag": "None"}});
        assert_eq!(not_signaled(&answer), Some(None));
    }
}
