//! What the monitor reads off the machine: the server and everything it
//! started, with the fields of upstream's sidecar (`native/resource-monitor`).
//! Linux reads `/proc`. Elsewhere `sysinfo`, the library the sidecar uses, is
//! asked; that path is compiled and compared with `/proc` here, and not tested
//! on such a machine.

use std::collections::{HashMap, HashSet, VecDeque};

use serde::Deserialize;
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
use talia_contracts_rpc::ResourceTelemetryIoSemantics;

use crate::procfs::{Procfs, Stat};

const MAX_NAME_BYTES: usize = 1_024;

/// `ResourceMonitorProcessSample`.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RawProcess {
    pub pid: u32,
    pub ppid: u32,
    pub start_time_ms: u64,
    pub run_time_ms: u64,
    pub name: String,
    /// The name, or the agent a script runtime runs. Never a command line.
    pub command: String,
    pub status: String,
    pub cpu_percent: f64,
    pub cpu_time_ms: u64,
    pub resident_bytes: u64,
    pub virtual_bytes: u64,
    pub io_read_bytes: u64,
    pub io_write_bytes: u64,
    pub io_semantics: ResourceTelemetryIoSemantics,
}

/// What one look at the machine found.
#[derive(Clone, Debug, Default)]
pub struct Reading {
    /// Every process of the machine.
    pub scanned: u64,
    /// Those of the server's that left before their details were read.
    pub inaccessible: u64,
    /// By process id.
    pub processes: Vec<RawProcess>,
}

pub trait Sampler: Send {
    fn read(&mut self, server_pid: u32) -> Result<Reading, String>;
}

/// The root and all below it (`select_tracked_pids`). A child cannot be older
/// than its parent: one that is was taken over with a reused process id.
fn tracked(rows: &[(u32, u32, u64)], root: u32) -> Vec<u32> {
    let mut children: HashMap<u32, Vec<(u32, u64)>> = HashMap::new();
    let mut started = HashMap::new();
    for &(pid, parent, start) in rows {
        children.entry(parent).or_default().push((pid, start));
        started.insert(pid, start);
    }
    let mut found = HashSet::new();
    let mut seen = HashSet::new();
    let mut queue: VecDeque<(u32, u64)> = started
        .get(&root)
        .map(|&start| (root, start))
        .into_iter()
        .collect();
    while let Some((pid, start)) = queue.pop_front() {
        if !seen.insert((pid, start)) {
            continue;
        }
        found.insert(pid);
        let below = children.get(&pid).into_iter().flatten();
        queue.extend(below.filter(|(_, child)| *child >= start));
    }
    let mut found: Vec<u32> = found.into_iter().collect();
    found.sort_unstable();
    found
}

fn truncated(mut name: String) -> String {
    if name.len() > MAX_NAME_BYTES {
        let mut end = MAX_NAME_BYTES;
        while !name.is_char_boundary(end) {
            end -= 1;
        }
        name.truncate(end);
    }
    name
}

/// `script_provider`: an agent run by a script runtime is named after the
/// agent.
fn label(name: &str, arguments: &[String]) -> String {
    let lower = name.to_ascii_lowercase();
    let runtime = lower.strip_suffix(".exe").unwrap_or(&lower);
    if !matches!(runtime, "node" | "bun" | "deno") {
        return name.to_owned();
    }
    let arguments: Vec<String> = arguments
        .iter()
        .map(|argument| argument.to_ascii_lowercase())
        .collect();
    let providers = [
        "codex",
        "claude",
        "cursor",
        "opencode",
        "grok",
        "antigravity",
    ];
    let runs = |provider: &str| {
        arguments.iter().any(|argument| {
            argument.contains(provider)
                || (provider == "antigravity" && argument.contains("gemini"))
        })
    };
    providers
        .into_iter()
        .find(|provider| runs(provider))
        .map_or_else(|| name.to_owned(), str::to_owned)
}

/// `/proc` of Linux, with the arithmetic `sysinfo` does on it.
#[derive(Clone, Debug, Default)]
pub struct ProcSampler {
    proc: Procfs,
    last: Times,
}

/// What a reading keeps for the average processor use of the next one, as the
/// sidecar's `System` does.
#[derive(Clone, Debug, Default)]
struct Times {
    /// Ticks of all processors together.
    machine: u64,
    /// When each process started and the ticks it had used.
    processes: HashMap<u32, (u64, u64)>,
}

impl ProcSampler {
    pub fn new(proc: Procfs) -> Self {
        Self {
            proc,
            last: Times::default(),
        }
    }

    /// The ticks of all processors so far, and how many processors there are.
    fn machine_ticks(&self) -> (u64, u32) {
        let text = std::fs::read_to_string(self.proc.path("stat")).unwrap_or_default();
        let mut ticks = 0;
        let mut processors = 0;
        for line in text.lines().filter_map(|line| line.strip_prefix("cpu")) {
            if let Some(all) = line.strip_prefix(' ') {
                let fields = all.split_ascii_whitespace();
                ticks = fields.filter_map(|field| field.parse::<u64>().ok()).sum();
            } else {
                processors += 1;
            }
        }
        (ticks, processors)
    }

    /// `compute_cpu_usage`: the share of one processor the process had since the
    /// last reading, and 0 where that one did not see it run.
    #[allow(clippy::cast_precision_loss)]
    fn cpu_percent(&self, stat: &Stat, machine: u64, processors: u32) -> f64 {
        let spent = machine.saturating_sub(self.last.machine);
        match self.last.processes.get(&stat.pid) {
            Some(&(start, used)) if start == stat.start_ticks && used > 0 && spent > 0 => {
                let each = spent as f64 / f64::from(processors.max(1));
                let percent = stat.cpu_ticks.saturating_sub(used) as f64 / each * 100.0;
                percent.min(f64::from(processors.max(1)) * 100.0)
            }
            _ => 0.0,
        }
    }

    fn process(&self, stat: &Stat, start_secs: u64, uptime: u64, ticks: u64) -> RawProcess {
        let page = rustix::param::page_size() as u64;
        let name = truncated(stat.name.clone());
        let arguments: Vec<String> = self
            .proc
            .read(stat.pid, "cmdline")
            .unwrap_or_default()
            .split(|&byte| byte == 0)
            .filter(|argument| !argument.is_empty())
            .map(|argument| String::from_utf8_lossy(argument).into_owned())
            .collect();
        let statm = self.proc.text(stat.pid, "statm");
        let mut pages = statm
            .as_deref()
            .unwrap_or_default()
            .split_ascii_whitespace()
            .map(|field| field.parse::<u64>().ok());
        let (virtual_bytes, resident_bytes) = match (pages.next(), pages.next()) {
            (Some(Some(size)), Some(Some(resident))) => {
                (size.saturating_mul(page), resident.saturating_mul(page))
            }
            _ => (stat.virtual_bytes, stat.rss_pages.saturating_mul(page)),
        };
        // Only the server's own user may read this.
        let io = self.proc.text(stat.pid, "io").unwrap_or_default();
        let counter = |name: &str| {
            let value = io.lines().find_map(|line| line.strip_prefix(name));
            value.and_then(|value| value.parse().ok()).unwrap_or(0)
        };
        RawProcess {
            pid: stat.pid,
            ppid: stat.parent,
            start_time_ms: start_secs.saturating_mul(1_000),
            run_time_ms: uptime
                .saturating_sub(stat.start_ticks / ticks)
                .saturating_mul(1_000),
            command: label(&name, &arguments),
            name,
            status: status(stat.state),
            // Read only where there is no earlier sample to compare with.
            cpu_percent: 0.0,
            cpu_time_ms: stat.cpu_ticks.saturating_mul(1_000) / ticks,
            resident_bytes,
            virtual_bytes,
            io_read_bytes: counter("read_bytes: "),
            io_write_bytes: counter("write_bytes: "),
            io_semantics: ResourceTelemetryIoSemantics::Storage,
        }
    }
}

/// The name Rust prints for `sysinfo`'s status, which is what the sidecar sends.
fn status(state: char) -> String {
    let name = match state {
        'R' => "Run",
        'S' => "Sleep",
        'I' => "Idle",
        'D' => "UninterruptibleDiskSleep",
        'Z' => "Zombie",
        'T' => "Stop",
        't' => "Tracing",
        'X' | 'x' => "Dead",
        'K' => "Wakekill",
        'W' => "Waking",
        'P' => "Parked",
        other => return format!("Unknown({})", u32::from(other)),
    };
    name.to_owned()
}

impl Sampler for ProcSampler {
    fn read(&mut self, server_pid: u32) -> Result<Reading, String> {
        let table = self.proc.table().map_err(|error| error.to_string())?;
        let boot = self.proc.boot_time().ok_or("/proc/stat has no boot time")?;
        let uptime = std::fs::read_to_string(self.proc.path("uptime"))
            .ok()
            .and_then(|text| text.split('.').next()?.parse::<u64>().ok())
            .ok_or("/proc/uptime cannot be read")?;
        let ticks = rustix::param::clock_ticks_per_second().max(1);
        let start = |stat: &Stat| boot.saturating_add(stat.start_ticks / ticks);
        let rows: Vec<(u32, u32, u64)> = table
            .iter()
            .map(|stat| (stat.pid, stat.parent, start(stat)))
            .collect();
        let by_pid: HashMap<u32, &Stat> = table.iter().map(|stat| (stat.pid, stat)).collect();
        let (machine, processors) = self.machine_ticks();
        let processes: Vec<RawProcess> = tracked(&rows, server_pid)
            .iter()
            .filter_map(|pid| by_pid.get(pid))
            .map(|stat| RawProcess {
                cpu_percent: self.cpu_percent(stat, machine, processors),
                ..self.process(stat, start(stat), uptime, ticks)
            })
            .collect();
        self.last = Times {
            machine,
            processes: table
                .iter()
                .map(|stat| (stat.pid, (stat.start_ticks, stat.cpu_ticks)))
                .collect(),
        };
        Ok(Reading {
            scanned: table.len() as u64,
            inaccessible: 0,
            processes,
        })
    }
}

/// The sidecar's own collection, for a machine without `/proc`.
#[derive(Default)]
pub struct SystemSampler {
    /// Lists every process; kept so that CPU use has something to compare with.
    system: System,
}

impl Sampler for SystemSampler {
    fn read(&mut self, server_pid: u32) -> Result<Reading, String> {
        let discovery = ProcessRefreshKind::nothing().with_cpu().without_tasks();
        self.system
            .refresh_processes_specifics(ProcessesToUpdate::All, true, discovery);
        let rows: Vec<(u32, u32, u64)> = self
            .system
            .processes()
            .iter()
            .map(|(pid, process)| {
                let parent = process.parent().map_or(0, Pid::as_u32);
                (pid.as_u32(), parent, process.start_time())
            })
            .collect();
        let found = tracked(&rows, server_pid);
        // Command lines and open handles are dropped after each look.
        let mut details = System::new();
        let pids: Vec<Pid> = found.iter().map(|&pid| Pid::from_u32(pid)).collect();
        let kind = ProcessRefreshKind::nothing()
            .with_memory()
            .with_cpu()
            .with_disk_usage()
            .with_cmd(UpdateKind::Always)
            .without_tasks();
        details.refresh_processes_specifics(ProcessesToUpdate::Some(&pids), true, kind);
        let processes: Vec<RawProcess> = pids
            .iter()
            .filter_map(|&pid| {
                let process = self.system.process(pid)?;
                let detail = details.process(pid)?;
                let name = truncated(process.name().to_string_lossy().into_owned());
                let arguments: Vec<String> = detail
                    .cmd()
                    .iter()
                    .map(|argument| argument.to_string_lossy().into_owned())
                    .collect();
                let disk = detail.disk_usage();
                Some(RawProcess {
                    pid: pid.as_u32(),
                    ppid: process.parent().map_or(0, Pid::as_u32),
                    start_time_ms: process.start_time().saturating_mul(1_000),
                    run_time_ms: process.run_time().saturating_mul(1_000),
                    command: label(&name, &arguments),
                    name,
                    status: format!("{:?}", process.status()),
                    cpu_percent: f64::from(process.cpu_usage()),
                    cpu_time_ms: process.accumulated_cpu_time(),
                    resident_bytes: detail.memory(),
                    virtual_bytes: detail.virtual_memory(),
                    io_read_bytes: disk.total_read_bytes,
                    io_write_bytes: disk.total_written_bytes,
                    io_semantics: ResourceTelemetryIoSemantics::Storage,
                })
            })
            .collect();
        Ok(Reading {
            scanned: rows.len() as u64,
            inaccessible: (found.len() - processes.len()) as u64,
            processes,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_child_older_than_its_parent_is_somebody_else_s() {
        let rows = [
            (1, 0, 0),
            (10, 1, 100),
            (11, 10, 100),
            (12, 11, 101),
            (13, 10, 99),
            (14, 13, 200),
            (15, 1, 300),
        ];
        assert_eq!(tracked(&rows, 10), [10, 11, 12]);
        assert_eq!(tracked(&rows, 99), [0; 0]);
    }

    #[test]
    fn a_script_runtime_is_named_after_the_agent_it_runs() {
        let run = |name: &str, argument: &str| label(name, &[argument.to_owned()]);
        assert_eq!(run("node", "/opt/Gemini/cli.js"), "antigravity");
        assert_eq!(run("Bun", "codex app-server"), "codex");
        assert_eq!(run("node", "server.js"), "node");
        assert_eq!(run("claude", "claude"), "claude");
    }

    /// The same processes, read by the library upstream's sidecar samples with.
    #[cfg(target_os = "linux")]
    #[test]
    fn proc_is_read_as_sysinfo_reads_it() {
        let mut child = std::process::Command::new("sleep")
            .arg("30")
            .spawn()
            .expect("a child");
        let root = std::process::id();
        let find = |reading: Reading| {
            let mut found = reading.processes.into_iter();
            found
                .find(|one| one.pid == child.id())
                .expect("the child is listed")
        };
        // Read a moment apart: a child that is still starting takes more memory in between.
        let (mut ours, mut theirs);
        let mut tries = 0;
        loop {
            ours = find(ProcSampler::default().read(root).expect("a reading"));
            theirs = find(SystemSampler::default().read(root).expect("a reading"));
            tries += 1;
            if tries == 200 || ours.resident_bytes == theirs.resident_bytes {
                break;
            }
        }
        child.kill().expect("the child ends");
        child.wait().expect("the child is gone");
        assert!(ours.run_time_ms.abs_diff(theirs.run_time_ms) <= 1_000);
        ours.run_time_ms = theirs.run_time_ms;
        ours.status.clone_from(&theirs.status);
        assert_eq!(ours, theirs);
    }
}
