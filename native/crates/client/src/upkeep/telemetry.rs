//! The resource monitor's reading and history (`ResourceTelemetryDiagnostics.tsx`, contracts
//! `resourceTelemetry.ts`).

use std::collections::{HashMap, HashSet};

use serde::Deserialize;

use super::diagnostics::tagged;
use crate::issues::ago;
use crate::time::Millis;

/// A stream: the reading there is, then every new one.
pub const SUBSCRIBE: &str = "subscribeResourceTelemetry";
pub const HISTORY: &str = "server.getResourceTelemetryHistory";
/// Starts a monitor that has failed again.
pub const RETRY: &str = "server.retryResourceTelemetry";

/// Which process, so that a number that was used again is another one.
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "camelCase", default)]
pub struct Identity {
    pub pid: u32,
    pub start_time_ms: u64,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Process {
    pub identity: Identity,
    pub ppid: u32,
    pub child_pids: Vec<u32>,
    pub depth: u32,
    pub name: String,
    pub command: String,
    pub category: String,
    pub cpu_percent: f64,
    pub cpu_time_ms: u64,
    pub resident_bytes: u64,
    pub io_read_bytes_per_second: f64,
    pub io_write_bytes_per_second: f64,
}

/// The name, else the program of the command.
fn program(name: &str, command: &str) -> String {
    if !name.trim().is_empty() {
        return name.to_owned();
    }
    let first = command.split_whitespace().next().unwrap_or(command);
    let first = first.strip_prefix(['"', '\'']).unwrap_or(first);
    let first = first.strip_suffix(['"', '\'']).unwrap_or(first);
    first
        .split(['\\', '/'])
        .rfind(|segment| !segment.is_empty())
        .unwrap_or(first)
        .to_owned()
}

impl Process {
    #[must_use]
    pub fn title(&self) -> String {
        program(&self.name, &self.command)
    }

    /// Only what the server started may be stopped from here.
    #[must_use]
    pub fn signalable(&self) -> bool {
        matches!(
            self.category.as_str(),
            "server-child" | "provider-root" | "terminal-root"
        )
    }
}

/// `categoryLabel`.
#[must_use]
pub fn category(word: &str) -> &'static str {
    match word {
        "server" => "Server",
        "server-child" => "Backend child",
        "provider-root" => "Provider",
        "terminal-root" => "Terminal",
        "electron-main" => "Electron main",
        "electron-renderer" => "Renderer",
        "electron-gpu" => "GPU",
        "electron-utility" => "Electron utility",
        "resource-monitor" => "Monitor",
        _ => "talia process",
    }
}

/// `visibleResourceTelemetryProcesses`: what a folded process hides is every one under it, but for
/// those that are roots of their own.
#[must_use]
pub fn visible<'a>(processes: &'a [Process], folded: &HashSet<Identity>) -> Vec<&'a Process> {
    let mut children: HashMap<u32, Vec<&Process>> = HashMap::new();
    for process in processes {
        children.entry(process.ppid).or_default().push(process);
    }
    let mut hidden = HashSet::new();
    let mut under: Vec<u32> = processes
        .iter()
        .filter(|process| folded.contains(&process.identity))
        .map(|process| process.identity.pid)
        .collect();
    while let Some(pid) = under.pop() {
        for child in children.get(&pid).into_iter().flatten() {
            if child.depth != 0 && hidden.insert(child.identity) {
                under.push(child.identity.pid);
            }
        }
    }
    processes
        .iter()
        .filter(|process| !hidden.contains(&process.identity))
        .collect()
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Aggregate {
    pub process_count: u64,
    pub current_cpu_percent: f64,
    pub cpu_time_ms: u64,
    pub current_rss_bytes: u64,
    pub peak_rss_bytes: u64,
    pub io_read_bytes: u64,
    pub io_write_bytes: u64,
    pub io_read_bytes_per_second: f64,
    pub io_write_bytes_per_second: f64,
    pub process_starts: u64,
    pub process_exits: u64,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Groups {
    pub backend: Aggregate,
    pub electron: Aggregate,
    pub monitor: Aggregate,
    #[serde(rename = "allT3")]
    pub all: Aggregate,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Source {
    pub status: String,
    #[serde(deserialize_with = "tagged")]
    pub last_sample_at: Option<String>,
    #[serde(deserialize_with = "tagged")]
    pub last_error: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Health {
    pub native: Source,
    pub desktop: Source,
    #[serde(deserialize_with = "tagged")]
    pub sidecar_version: Option<String>,
    #[serde(deserialize_with = "tagged")]
    pub sidecar_pid: Option<u32>,
    pub restart_count: u64,
    pub collection_duration_micros: f64,
    pub scanned_process_count: u64,
    pub retained_process_count: u64,
    pub inaccessible_process_count: u64,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Power {
    pub idle: String,
    pub idle_seconds: Option<f64>,
    pub locked: String,
    pub suspended: bool,
    pub on_battery: String,
    pub low_power_mode: String,
    pub thermal_state: String,
}

impl Power {
    /// Whether the machine's desktop has said anything.
    #[must_use]
    pub fn known(&self) -> bool {
        [
            &self.on_battery,
            &self.low_power_mode,
            &self.idle,
            &self.locked,
            &self.thermal_state,
        ]
        .iter()
        .any(|one| !one.is_empty() && *one != "unknown")
    }
}

/// `"true"`, `"false"` or neither, in the words for each.
#[must_use]
pub fn state_words(value: &str, yes: &'static str, no: &'static str) -> &'static str {
    match value {
        "true" => yes,
        "false" => no,
        _ => "Unknown",
    }
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Operation {
    pub component: String,
    pub operation: String,
    pub logical_read_bytes: u64,
    pub logical_write_bytes: u64,
    pub count: u64,
    pub duration_ms: f64,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct Attribution {
    pub entries: Vec<Operation>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Snapshot {
    pub read_at: String,
    pub sample_interval_ms: u64,
    pub processes: Vec<Process>,
    pub groups: Groups,
    pub power: Power,
    #[serde(deserialize_with = "tagged")]
    pub speed_limit_percent: Option<f64>,
    pub attribution: Attribution,
    pub health: Health,
}

impl Snapshot {
    /// Why nothing was measured, when the monitor is down and named no process: the zeroed totals
    /// are then unknown, not zero.
    #[must_use]
    pub fn unavailable(&self) -> Option<&str> {
        let down = matches!(
            self.health.native.status.as_str(),
            "unavailable" | "stopped"
        );
        (down && self.processes.is_empty()).then(|| {
            let why = self.health.native.last_error.as_deref();
            why.unwrap_or("The native process monitor is unavailable.")
        })
    }

    /// The native monitor's history is there to be shown, so the older one is not asked.
    #[must_use]
    pub fn has_timeline(&self) -> bool {
        !matches!(
            self.health.native.status.as_str(),
            "unavailable" | "stopped"
        )
    }

    /// `Updated 5m ago`.
    #[must_use]
    pub fn updated(&self, now: Millis) -> String {
        match ago(&self.read_at, now) {
            words if words.is_empty() => "Waiting for sample".to_owned(),
            words => format!("Updated {words}"),
        }
    }
}

/// `shouldShowResourceMonitorRetry`.
#[must_use]
pub fn may_retry(status: Option<&str>, error: bool) -> bool {
    match status {
        None => error,
        Some(status) => matches!(status, "degraded" | "unavailable" | "stopped"),
    }
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Bucket {
    pub started_at: String,
    pub avg_cpu_percent: f64,
    pub max_cpu_percent: f64,
    pub io_read_bytes: u64,
    pub io_write_bytes: u64,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Summary {
    pub identity: Identity,
    pub name: String,
    pub command: String,
    pub category: String,
    pub max_cpu_percent: f64,
    pub cpu_time_ms: u64,
    pub peak_rss_bytes: u64,
    pub io_read_bytes: u64,
    pub io_write_bytes: u64,
    pub sample_count: u64,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct History {
    pub buckets: Vec<Bucket>,
    pub top_processes: Vec<Summary>,
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_monitor_that_is_down_with_nothing_read_is_unknown_and_may_be_started_again() {
        let read: Snapshot = serde_json::from_value(json!({
            "groups": {"allT3": {"processCount": 3}},
            "speedLimitPercent": {"_tag": "Some", "value": 80},
            "health": {"native": {"status": "stopped", "lastError": {"_tag": "Some", "value": "gone"}}},
        }))
        .unwrap();
        assert_eq!(read.groups.all.process_count, 3);
        assert_eq!(read.speed_limit_percent, Some(80.0));
        assert_eq!(read.unavailable(), Some("gone"));
        assert!(!read.has_timeline());
        assert!(may_retry(Some("stopped"), false));
        assert!(!may_retry(Some("healthy"), true));
        assert!(may_retry(None, true));
    }
}
