//! `server.getProcessDiagnostics` (upstream `diagnostics/ProcessDiagnostics.ts`):
//! the processes below the server's own. Upstream has them from its native
//! monitor; these are read from `/proc` when asked.

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::sync::{Mutex, PoisonError};

use serde_json::{Value, json};

struct Stat {
    pid: u32,
    ppid: u32,
    state: char,
    name: String,
    /// CPU time used so far, in clock ticks.
    cpu_ticks: u64,
    /// When it started, in clock ticks since boot.
    start_ticks: u64,
    rss_pages: u64,
}

/// `/proc/<pid>/stat`. The name is in brackets and may hold brackets itself.
fn parse_stat(text: &str) -> Option<Stat> {
    let (pid, rest) = text.split_once(" (")?;
    let (name, rest) = rest.rsplit_once(") ")?;
    let fields: Vec<&str> = rest.split_ascii_whitespace().collect();
    let number = |index: usize| fields.get(index)?.parse::<u64>().ok();
    Some(Stat {
        pid: pid.parse().ok()?,
        ppid: fields.get(1)?.parse().ok()?,
        state: fields.first()?.chars().next()?,
        name: name.to_owned(),
        cpu_ticks: number(11)? + number(12)?,
        start_ticks: number(19)?,
        rss_pages: number(21)?,
    })
}

/// The names upstream's monitor uses for the states.
fn status(state: char) -> &'static str {
    match state {
        'R' => "Run",
        'S' => "Sleep",
        'D' => "UninterruptibleDiskSleep",
        'Z' => "Zombie",
        'T' => "Stop",
        't' => "Tracing",
        'X' | 'x' => "Dead",
        'I' => "Idle",
        'P' => "Parked",
        _ => "Unknown",
    }
}

/// What a process is shown as. Never its command line, which may hold anything:
/// an agent run by a script runtime is named after the agent
/// (`native/resource-monitor`, `script_provider`).
fn label(name: &str, command_line: &[u8]) -> String {
    if !matches!(name, "node" | "bun" | "deno") {
        return name.to_owned();
    }
    let command_line = String::from_utf8_lossy(command_line).to_ascii_lowercase();
    let providers = ["codex", "claude", "cursor", "opencode", "grok"];
    let found = providers
        .into_iter()
        .find(|provider| command_line.contains(provider));
    let found = found.or_else(|| {
        let antigravity = command_line.contains("antigravity") || command_line.contains("gemini");
        antigravity.then_some("antigravity")
    });
    found.unwrap_or(name).to_owned()
}

/// `formatElapsed`.
fn elapsed(seconds: u64) -> String {
    let (hours, minutes, seconds) = (seconds / 3600, seconds % 3600 / 60, seconds % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
    }
}

/// CPU ticks and the time they were read, by pid and start.
type Readings = HashMap<(u32, u64), (u64, i64)>;

pub(crate) struct Processes {
    /// The server.
    root: u32,
    /// What a process used since the last reading is its load now.
    last: Mutex<Readings>,
}

impl Processes {
    pub(crate) fn below(root: u32) -> Self {
        Self {
            root,
            last: Mutex::default(),
        }
    }

    /// The answer at `now`, in milliseconds since the epoch. `read_at` is the
    /// same time as the wire writes it.
    pub(crate) fn read(&self, now: i64, read_at: Value) -> Value {
        let (processes, error) = match self.list(now) {
            Some(processes) => (processes, json!({"_tag": "None"})),
            None => {
                let message = "Process diagnostics are only read on Linux.";
                let error = json!({"_tag": "Some", "value": {"message": message}});
                (Vec::new(), error)
            }
        };
        let total = |key: &str| {
            let values = processes.iter().filter_map(|process| process[key].as_u64());
            values.sum::<u64>()
        };
        let cpu = processes
            .iter()
            .filter_map(|one| one["cpuPercent"].as_f64());
        let cpu = cpu.fold(0.0, |total, one| total + one);
        json!({
            "serverPid": self.root,
            "readAt": read_at,
            "processCount": processes.len(),
            "totalRssBytes": total("rssBytes"),
            "totalCpuPercent": cpu,
            "processes": processes,
            "error": error,
        })
    }

    /// The descendants of the root, each after its parent.
    fn list(&self, now: i64) -> Option<Vec<Value>> {
        let boot = fs::read_to_string("/proc/stat").ok()?;
        let boot: u64 = boot
            .lines()
            .find_map(|line| line.strip_prefix("btime "))?
            .parse()
            .ok()?;
        let ticks = rustix::param::clock_ticks_per_second().max(1);
        let page = rustix::param::page_size() as u64;

        let mut children: BTreeMap<u32, BTreeMap<u32, Stat>> = BTreeMap::new();
        for entry in fs::read_dir("/proc").ok()?.flatten() {
            // Gone by now, or not a process.
            let stat = fs::read_to_string(entry.path().join("stat")).ok();
            if let Some(stat) = stat.as_deref().and_then(parse_stat) {
                children
                    .entry(stat.ppid)
                    .or_default()
                    .insert(stat.pid, stat);
            }
        }

        let mut last = self.last.lock().unwrap_or_else(PoisonError::into_inner);
        let mut seen = Readings::new();
        let mut processes = Vec::new();
        let mut waiting: Vec<(Stat, usize)> = Vec::new();
        let below = |children: &mut BTreeMap<u32, BTreeMap<u32, Stat>>, parent, depth| {
            let found = children.remove(&parent).unwrap_or_default();
            found.into_values().rev().map(move |stat| (stat, depth))
        };
        waiting.extend(below(&mut children, self.root, 0));
        while let Some((stat, depth)) = waiting.pop() {
            let started = boot + stat.start_ticks / ticks;
            let running = u64::try_from(now / 1000)
                .unwrap_or(0)
                .saturating_sub(started);
            let key = (stat.pid, stat.start_ticks);
            let (used, seconds) = match last.get(&key) {
                Some(&(before, at)) if now > at => (
                    stat.cpu_ticks.saturating_sub(before),
                    (now - at) as f64 / 1000.0,
                ),
                _ => (stat.cpu_ticks, running as f64),
            };
            seen.insert(key, (stat.cpu_ticks, now));
            let cpu = if seconds > 0.0 {
                used as f64 / ticks as f64 / seconds * 100.0
            } else {
                0.0
            };
            let command_line = fs::read(format!("/proc/{}/cmdline", stat.pid)).unwrap_or_default();
            let name = label(&stat.name, &command_line);
            let child_pids: Vec<u32> = children
                .get(&stat.pid)
                .map(|found| found.keys().copied().collect())
                .unwrap_or_default();
            processes.push(json!({
                "pid": stat.pid,
                "startTimeMs": started * 1000,
                "ppid": stat.ppid,
                "pgid": {"_tag": "None"},
                "status": status(stat.state),
                "cpuPercent": cpu,
                "rssBytes": stat.rss_pages * page,
                "elapsed": elapsed(running),
                "command": name,
                "name": name,
                "depth": depth,
                "childPids": child_pids,
            }));
            waiting.extend(below(&mut children, stat.pid, depth + 1));
        }
        *last = seen;
        Some(processes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_with_brackets_is_read() {
        let line = "42 (a) (b) S 7 1 1 0 -1 0 0 0 0 0 3 4 0 0 20 0 1 0 500 1000 25 0";
        let stat = parse_stat(line).expect("a process");
        assert_eq!((stat.pid, stat.ppid, stat.state), (42, 7, 'S'));
        assert_eq!(stat.name, "a) (b");
        assert_eq!(
            (stat.cpu_ticks, stat.start_ticks, stat.rss_pages),
            (7, 500, 25)
        );
    }

    #[test]
    fn a_process_is_never_shown_by_its_command_line() {
        assert_eq!(label("sh", b"sh\0-c\0echo secret"), "sh");
        assert_eq!(label("node", b"node\0/x/claude/cli.js"), "claude");
        assert_eq!(label("node", b"node\0server.js\0--key=secret"), "node");
    }

    #[test]
    fn elapsed_is_written_as_upstream_does() {
        assert_eq!(elapsed(5), "0:05");
        assert_eq!(elapsed(3725), "1:02:05");
    }
}
