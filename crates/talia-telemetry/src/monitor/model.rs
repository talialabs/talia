//! `resourceTelemetry/Model.ts` for a server with no sidecar and no desktop
//! app: every process is the server's, so there are no Electron or monitor
//! processes to tell apart.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};

use serde::Deserialize;
use talia_contracts::DateTimeUtc;
use talia_contracts_rpc::{
    ResourceTelemetryAggregate, ResourceTelemetryGroups, ResourceTelemetryProcess,
    ResourceTelemetryProcessCategory as Category, ResourceTelemetryProcessIdentity,
};

use super::sample::RawProcess;

/// A difference over more than this says nothing about a rate.
pub const MAX_DELTA_INTERVAL_MS: i64 = 30_000;

/// One recorded reading (`ResourceMonitorSnapshotEvent`).
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Sample {
    /// Counts up by one, so that a gap shows.
    pub sequence: u64,
    pub sampled_at_unix_ms: i64,
    pub collection_duration_micros: u64,
    pub scanned_process_count: u64,
    pub inaccessible_process_count: u64,
    pub processes: Vec<RawProcess>,
}

/// A process id and when it started: an id alone is reused.
pub type Identity = (u32, u64);

#[derive(Clone, Debug)]
pub struct ProcessState {
    pub process: ResourceTelemetryProcess,
    pub sampled_at_ms: i64,
}

pub type Previous = HashMap<Identity, ProcessState>;

/// What all processes so far have used, gone ones included.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counters {
    pub cpu_time_ms: u64,
    pub io_read_bytes: u64,
    pub io_write_bytes: u64,
    pub process_starts: u64,
    pub process_exits: u64,
}

/// What one process used since the reading before.
#[derive(Clone, Debug)]
pub struct Delta {
    pub cpu_time_ms: u64,
    pub io_read_bytes: u64,
    pub io_write_bytes: u64,
    pub process: ResourceTelemetryProcess,
}

pub fn identity(process: &ResourceTelemetryProcess) -> Identity {
    let pid = u32::try_from(process.identity.pid).unwrap_or(0);
    (pid, process.identity.start_time_ms)
}

/// `new Date(millis)`.
pub fn instant(millis: i64) -> DateTimeUtc {
    DateTimeUtc::from_epoch_millis(millis).unwrap_or_default()
}

/// The name, or for a script runtime the agent its label names.
fn command_label(name: &str, command: &str) -> String {
    let lower = name.to_lowercase();
    let runtime = lower.strip_suffix(".exe").unwrap_or(&lower);
    if !matches!(runtime, "node" | "bun" | "deno") {
        return name.to_owned();
    }
    let command = command.to_lowercase();
    let groups: [(&[&str], &str); 6] = [
        (&["codex"], "codex"),
        (&["claude"], "claude"),
        (&["cursor"], "cursor"),
        (&["opencode"], "opencode"),
        (&["grok"], "grok"),
        (&["antigravity", "gemini"], "antigravity"),
    ];
    let found = groups
        .iter()
        .find(|(words, _)| words.iter().any(|word| command.contains(word)));
    found.map_or_else(|| name.to_owned(), |(_, label)| (*label).to_owned())
}

fn since(current: u64, previous: u64, elapsed_ms: i64) -> u64 {
    if elapsed_ms <= 0 || elapsed_ms > MAX_DELTA_INTERVAL_MS {
        return 0;
    }
    current.saturating_sub(previous)
}

/// `sampleProcessDelta`.
#[allow(clippy::cast_precision_loss)]
fn delta(
    raw: &RawProcess,
    before: Option<&ProcessState>,
    sampled_at_ms: i64,
    category: Category,
    child_pids: Vec<u64>,
    depth: u64,
) -> Delta {
    let elapsed = before.map_or(0, |before| sampled_at_ms - before.sampled_at_ms);
    let used = |current: u64, earlier: fn(&ResourceTelemetryProcess) -> u64| {
        before.map_or(0, |before| {
            since(current, earlier(&before.process), elapsed)
        })
    };
    let cpu_time_ms = used(raw.cpu_time_ms, |process| process.cpu_time_ms);
    let io_read_bytes = used(raw.io_read_bytes, |process| process.io_read_bytes);
    let io_write_bytes = used(raw.io_write_bytes, |process| process.io_write_bytes);
    let cpu_percent = match before {
        Some(_) if elapsed > 0 && elapsed <= MAX_DELTA_INTERVAL_MS => {
            (cpu_time_ms as f64 / elapsed as f64) * 100.0
        }
        _ => raw.cpu_percent,
    };
    let finite = |value: f64| {
        if value.is_finite() {
            value.max(0.0)
        } else {
            0.0
        }
    };
    let per_second = |bytes: u64| match elapsed > 0 {
        true => finite(bytes as f64 * 1_000.0 / elapsed as f64),
        false => 0.0,
    };
    let sampled_at = instant(sampled_at_ms);
    let peak = before.map_or(0, |before| before.process.peak_resident_bytes);
    let process = ResourceTelemetryProcess {
        identity: ResourceTelemetryProcessIdentity {
            pid: u64::from(raw.pid),
            start_time_ms: raw.start_time_ms,
        },
        ppid: u64::from(raw.ppid),
        child_pids,
        depth,
        name: raw.name.clone(),
        command: command_label(&raw.name, &raw.command),
        status: raw.status.clone(),
        category,
        electron_type: None,
        electron_service_name: None,
        cpu_percent: finite(cpu_percent).into(),
        cpu_time_ms: raw.cpu_time_ms,
        resident_bytes: raw.resident_bytes,
        peak_resident_bytes: raw.resident_bytes.max(peak),
        virtual_bytes: raw.virtual_bytes,
        io_read_bytes: raw.io_read_bytes,
        io_write_bytes: raw.io_write_bytes,
        io_read_bytes_per_second: per_second(io_read_bytes).into(),
        io_write_bytes_per_second: per_second(io_write_bytes).into(),
        io_semantics: raw.io_semantics,
        idle_wakeups_per_second: None,
        run_time_ms: raw.run_time_ms,
        first_seen_at: before.map_or(sampled_at, |before| before.process.first_seen_at),
        last_seen_at: sampled_at,
    };
    Delta {
        cpu_time_ms,
        io_read_bytes,
        io_write_bytes,
        process,
    }
}

/// Places the processes of a reading in the server's tree and compares each with
/// what `previous` has of it (`mergeProcesses`). Answers them in tree order,
/// with what to compare the next reading with.
pub fn merge(server_pid: u32, sample: &Sample, previous: &Previous) -> (Vec<Delta>, Previous) {
    // As a `Map` by process id: the last of an id wins, in the first one's place.
    let mut processes: Vec<&RawProcess> = Vec::with_capacity(sample.processes.len());
    let mut places: HashMap<u32, usize> = HashMap::new();
    for raw in &sample.processes {
        match places.get(&raw.pid) {
            Some(&at) => processes[at] = raw,
            None => {
                places.insert(raw.pid, processes.len());
                processes.push(raw);
            }
        }
    }
    let mut children: HashMap<u32, Vec<u32>> = HashMap::new();
    for raw in &processes {
        children.entry(raw.ppid).or_default().push(raw.pid);
    }
    for below in children.values_mut() {
        below.sort_unstable();
    }
    let mut depths: HashMap<u32, u64> = HashMap::new();
    let mut queue = VecDeque::from([(server_pid, 0_u64)]);
    while let Some((pid, depth)) = queue.pop_front() {
        if depths.contains_key(&pid) {
            continue;
        }
        depths.insert(pid, depth);
        for &child in children.get(&pid).into_iter().flatten() {
            if !depths.contains_key(&child) {
                queue.push_back((child, depth + 1));
            }
        }
    }

    let mut next = Previous::new();
    let mut deltas: BTreeMap<u32, Delta> = BTreeMap::new();
    for raw in &processes {
        let key = (raw.pid, raw.start_time_ms);
        let category = match raw.pid == server_pid {
            true => Category::Server,
            false => Category::ServerChild,
        };
        let below = children.get(&raw.pid).into_iter().flatten();
        let merged = delta(
            raw,
            previous.get(&key),
            sample.sampled_at_unix_ms,
            category,
            below.map(|&pid| u64::from(pid)).collect(),
            depths.get(&raw.pid).copied().unwrap_or(0),
        );
        let state = ProcessState {
            process: merged.process.clone(),
            sampled_at_ms: sample.sampled_at_unix_ms,
        };
        next.insert(key, state);
        deltas.insert(raw.pid, merged);
    }

    // The server's tree first, then whatever hangs from nothing in it.
    let mut rest: Vec<(u64, u32)> = deltas
        .iter()
        .map(|(&pid, delta)| (delta.process.depth, pid))
        .collect();
    rest.sort_unstable();
    let roots = std::iter::once(server_pid).chain(rest.into_iter().map(|(_, pid)| pid));
    let mut ordered = Vec::with_capacity(deltas.len());
    let mut visited = HashSet::new();
    for root in roots {
        let mut stack = vec![root];
        while let Some(pid) = stack.pop() {
            if !visited.insert(pid) {
                continue;
            }
            let Some(delta) = deltas.remove(&pid) else {
                continue;
            };
            ordered.push(delta);
            stack.extend(children.get(&pid).into_iter().flatten().rev());
        }
    }
    (ordered, next)
}

/// Adds a reading's use, the processes new in it and those gone from it
/// (`applyLifecycleCounters`).
pub fn count(counters: &mut Counters, deltas: &[Delta], next: &Previous, previous: &Previous) {
    for delta in deltas {
        counters.cpu_time_ms += delta.cpu_time_ms;
        counters.io_read_bytes += delta.io_read_bytes;
        counters.io_write_bytes += delta.io_write_bytes;
    }
    let new = next.keys().filter(|key| !previous.contains_key(key));
    counters.process_starts += new.count() as u64;
    let gone = previous.keys().filter(|key| !next.contains_key(key));
    counters.process_exits += gone.count() as u64;
}

fn aggregate(deltas: &[Delta], counters: Counters) -> ResourceTelemetryAggregate {
    // In tree order, as upstream adds: the order decides the last digit.
    let processes = || deltas.iter().map(|delta| &delta.process);
    let sum = |value: fn(&ResourceTelemetryProcess) -> f64| {
        processes().fold(0.0, |total, process| total + value(process))
    };
    ResourceTelemetryAggregate {
        process_count: deltas.len() as u64,
        current_cpu_percent: sum(|process| process.cpu_percent.get()).into(),
        cpu_time_ms: counters.cpu_time_ms,
        current_rss_bytes: processes().map(|process| process.resident_bytes).sum(),
        peak_rss_bytes: processes().map(|process| process.peak_resident_bytes).sum(),
        io_read_bytes: counters.io_read_bytes,
        io_write_bytes: counters.io_write_bytes,
        io_read_bytes_per_second: sum(|process| process.io_read_bytes_per_second.get()).into(),
        io_write_bytes_per_second: sum(|process| process.io_write_bytes_per_second.get()).into(),
        process_starts: counters.process_starts,
        process_exits: counters.process_exits,
    }
}

/// The server and its processes are all there is: Electron and a sidecar are
/// empty groups.
pub fn groups(deltas: &[Delta], counters: Counters) -> ResourceTelemetryGroups {
    let none = aggregate(&[], Counters::default());
    let all = aggregate(deltas, counters);
    ResourceTelemetryGroups {
        backend: all.clone(),
        electron: none.clone(),
        monitor: none,
        all_t3: all,
    }
}
