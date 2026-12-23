//! `server.getProcessDiagnostics` (upstream `diagnostics/ProcessDiagnostics.ts`):
//! the processes below the server's own. Upstream has them from its native
//! monitor; these are read from `/proc` when asked, and on a Mac through the
//! collection that monitor does (`talia-telemetry`'s port of it).

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::sync::{Mutex, PoisonError};

use serde_json::{Value, json};
use talia_telemetry::{RawProcess, Sampler, SystemSampler};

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

/// Where the processes come from.
enum Source {
    /// `/proc`. What a process used since the last reading is its load now.
    Proc(Mutex<Readings>),
    /// A Mac: the library keeps what it last read.
    System(Box<Mutex<SystemSampler>>),
}

impl Source {
    fn system() -> Self {
        Self::System(Box::default())
    }
}

/// One process, as either source has it.
struct Process {
    pid: u32,
    ppid: u32,
    status: String,
    cpu_percent: f64,
    rss_bytes: u64,
    started_ms: u64,
    running_seconds: u64,
    name: String,
}

/// The descendants of `root` among the processes by parent and id, each after
/// its parent, made into entries of the answer.
fn tree<T>(
    root: u32,
    mut children: BTreeMap<u32, BTreeMap<u32, T>>,
    mut read: impl FnMut(T) -> Process,
) -> Vec<Value> {
    let below = |children: &mut BTreeMap<u32, BTreeMap<u32, T>>, parent, depth: usize| {
        let found = children.remove(&parent).unwrap_or_default();
        found.into_values().rev().map(move |one| (one, depth))
    };
    let mut processes = Vec::new();
    let mut waiting: Vec<(T, usize)> = Vec::new();
    waiting.extend(below(&mut children, root, 0));
    while let Some((one, depth)) = waiting.pop() {
        let one = read(one);
        let child_pids: Vec<u32> = children
            .get(&one.pid)
            .map(|found| found.keys().copied().collect())
            .unwrap_or_default();
        processes.push(json!({
            "pid": one.pid,
            "startTimeMs": one.started_ms,
            "ppid": one.ppid,
            "pgid": {"_tag": "None"},
            "status": one.status,
            "cpuPercent": one.cpu_percent,
            "rssBytes": one.rss_bytes,
            "elapsed": elapsed(one.running_seconds),
            "command": one.name,
            "name": one.name,
            "depth": depth,
            "childPids": child_pids,
        }));
        waiting.extend(below(&mut children, one.pid, depth + 1));
    }
    processes
}

pub(crate) struct Processes {
    /// The server.
    root: u32,
    source: Source,
}

impl Processes {
    pub(crate) fn below(root: u32) -> Self {
        let source = match cfg!(target_os = "macos") {
            true => Source::system(),
            false => Source::Proc(Mutex::default()),
        };
        Self { root, source }
    }

    /// The answer at `now`, in milliseconds since the epoch. `read_at` is the
    /// same time as the wire writes it.
    pub(crate) fn read(&self, now: i64, read_at: Value) -> Value {
        let listed = match &self.source {
            Source::Proc(last) => self
                .list_proc(last, now)
                .ok_or_else(|| "The processes cannot be read from /proc.".to_owned()),
            Source::System(sampler) => self.list_system(sampler),
        };
        let (processes, error) = match listed {
            Ok(processes) => (processes, json!({"_tag": "None"})),
            Err(message) => {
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

    fn list_system(&self, sampler: &Mutex<SystemSampler>) -> Result<Vec<Value>, String> {
        let mut sampler = sampler.lock().unwrap_or_else(PoisonError::into_inner);
        let reading = sampler.read(self.root)?;
        let mut children: BTreeMap<u32, BTreeMap<u32, RawProcess>> = BTreeMap::new();
        for process in reading.processes {
            if process.pid != self.root {
                let siblings = children.entry(process.ppid).or_default();
                siblings.insert(process.pid, process);
            }
        }
        Ok(tree(self.root, children, |one| Process {
            pid: one.pid,
            ppid: one.ppid,
            status: one.status,
            cpu_percent: one.cpu_percent,
            rss_bytes: one.resident_bytes,
            started_ms: one.start_time_ms,
            running_seconds: one.run_time_ms / 1000,
            name: one.command,
        }))
    }

    fn list_proc(&self, last: &Mutex<Readings>, now: i64) -> Option<Vec<Value>> {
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

        let mut last = last.lock().unwrap_or_else(PoisonError::into_inner);
        let mut seen = Readings::new();
        let processes = tree(self.root, children, |stat| {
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
            let cpu_percent = if seconds > 0.0 {
                used as f64 / ticks as f64 / seconds * 100.0
            } else {
                0.0
            };
            let command_line = fs::read(format!("/proc/{}/cmdline", stat.pid)).unwrap_or_default();
            Process {
                pid: stat.pid,
                ppid: stat.ppid,
                status: status(stat.state).to_owned(),
                cpu_percent,
                rss_bytes: stat.rss_pages * page,
                started_ms: started * 1000,
                running_seconds: running,
                name: label(&stat.name, &command_line),
            }
        });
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

    /// The way a Mac is read, against `/proc` of this machine.
    #[cfg(target_os = "linux")]
    #[test]
    fn the_processes_are_the_same_read_as_on_a_mac() {
        let mut shell = std::process::Command::new("sh")
            .args(["-c", "sleep 30 & echo; wait"])
            .stdout(std::process::Stdio::piped())
            .spawn()
            .expect("a shell");
        let mut line = [0; 1];
        let output = shell.stdout.as_mut().expect("piped");
        std::io::Read::read_exact(output, &mut line).expect("a line");
        let root = std::process::id();
        let now = 0;
        let ours = Processes::below(root).read(now, Value::Null);
        let system = Processes {
            root,
            source: Source::system(),
        };
        let theirs = system.read(now, Value::Null);
        // The shell and its `sleep`; other tests may run programs beside it.
        let family = |answer: &Value| {
            let all = answer["processes"].as_array().expect("processes").clone();
            let at = all.iter().position(|one| one["pid"] == shell.id());
            let at = at.expect("the shell");
            all[at..at + 2].to_vec()
        };
        let (ours, theirs) = (family(&ours), family(&theirs));
        let sleep = theirs[1]["pid"].clone();
        let kill = std::process::Command::new("kill")
            .arg(sleep.to_string())
            .status();
        assert!(kill.expect("kill").success());
        shell.wait().expect("the shell ends with its child");
        for (ours, theirs) in ours.iter().zip(&theirs) {
            for key in ["pid", "ppid", "command", "name", "depth", "childPids"] {
                assert_eq!(ours[key], theirs[key], "{key}");
            }
            let started = |one: &Value| one["startTimeMs"].as_u64().expect("a time");
            assert!(started(ours).abs_diff(started(theirs)) <= 1000);
            assert!(theirs["rssBytes"].as_u64() > Some(0));
            assert!(theirs["status"].is_string());
        }
        assert_eq!(theirs[0]["childPids"], json!([sleep]));
        assert_eq!(theirs[1]["depth"], 1);
    }
}
