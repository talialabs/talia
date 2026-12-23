//! What the server's own cgroup allows and has used of the processors and of
//! memory, so that a container or a service with limits is not shown as the
//! whole machine (`serverCgroup`, `readServerCpu` and `sample` in upstream's
//! `HostResources.ts`). Version 2 only, as upstream: on a machine with only
//! version 1 the machine's own numbers stand.

use std::collections::HashSet;
use std::path::PathBuf;

/// The files of `/proc` and `/sys`, so that a test can hand in made-up ones.
pub(crate) trait Files: Send + Sync {
    /// Empty when the file cannot be read.
    fn read(&self, path: &str) -> String;
}

/// The files below a directory, `/` outside tests.
pub(crate) struct Under(pub PathBuf);

impl Files for Under {
    fn read(&self, path: &str) -> String {
        std::fs::read_to_string(self.0.join(path.trim_start_matches('/'))).unwrap_or_default()
    }
}

const CGROUP_ROOT: &str = "/sys/fs/cgroup";

/// Where `/proc/self/mountinfo` mounts cgroup v2.
pub(crate) fn root(files: &dyn Files) -> String {
    let mounts = files.read("/proc/self/mountinfo");
    let mounted: Vec<&str> = mounts
        .lines()
        .filter(|line| line.contains(" - cgroup2 "))
        .filter_map(|line| line.split(' ').nth(4))
        .collect();
    match mounted.first() {
        Some(first) if !mounted.contains(&CGROUP_ROOT) => first.replace("\\040", " "),
        _ => CGROUP_ROOT.to_owned(),
    }
}

/// The server's own cgroup below `root`, which is `/` inside a container.
pub(crate) fn server(files: &dyn Files, root: &str) -> Option<String> {
    let groups = files.read("/proc/self/cgroup");
    let path = groups
        .lines()
        .find_map(|line| line.strip_prefix("0::"))
        .filter(|path| path.starts_with('/'))?;
    Some(format!("{root}{}", path.strip_suffix('/').unwrap_or(path)))
}

/// The number after `name` at the start of a line.
pub(crate) fn field(text: &str, name: &str) -> Option<u64> {
    let line = text.lines().find_map(|line| line.strip_prefix(name))?;
    line.split_ascii_whitespace().next()?.parse().ok()
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Limit {
    /// CPUs the cgroup's `cpu.max` allows.
    pub quota: Option<f64>,
    /// The cgroup's `usage_usec`.
    pub usage: Option<u64>,
}

pub(crate) fn cpu_limit(files: &dyn Files, cgroup: Option<&str>) -> Limit {
    let quota = cgroup.and_then(|cgroup| {
        let text = files.read(&format!("{cgroup}/cpu.max"));
        let (quota, period) = text.trim().split_once(' ')?;
        Some(quota.parse::<u64>().ok()? as f64 / period.parse::<u64>().ok()? as f64)
    });
    let usage = cgroup.filter(|_| quota.is_some()).and_then(|cgroup| {
        field(
            &files.read(&format!("{cgroup}/cpu.stat")),
            "usage_usec ",
        )
    });
    Limit { quota, usage }
}

/// Linux CPU list syntax, as in `Cpus_allowed_list`: `0-3,8,10-11`.
fn cpu_list(list: &str) -> Option<HashSet<u32>> {
    let mut cpus = HashSet::new();
    for range in list.split(',') {
        let range = range.trim();
        let (first, last) = range.split_once('-').unwrap_or((range, range));
        let (first, last): (u32, u32) = (first.parse().ok()?, last.parse().ok()?);
        if last.saturating_sub(first) > 1 << 16 {
            return None;
        }
        cpus.extend(first..=last);
    }
    Some(cpus)
}

/// Idle and all ticks and the number of the CPUs of `/proc/stat` that are in
/// `allowed`. Without a list, as Node's `os.cpus` counts them: every CPU, and
/// neither waits for the disk nor interrupts in software.
fn ticks(stat: &str, allowed: Option<&HashSet<u32>>) -> (u64, u64, usize) {
    let (mut idle, mut total, mut count) = (0, 0, 0);
    for line in stat.lines() {
        let Some((id, counters)) = line
            .strip_prefix("cpu")
            .and_then(|line| line.split_once(' '))
        else {
            continue;
        };
        let Ok(id) = id.parse::<u32>() else { continue };
        if allowed.is_some_and(|allowed| !allowed.contains(&id)) {
            continue;
        }
        let counters: Vec<u64> = counters
            .split_ascii_whitespace()
            .map(|one| one.parse().unwrap_or(0))
            .collect();
        let at = |index: usize| counters.get(index).copied().unwrap_or(0);
        // user nice system idle iowait irq softirq steal
        let (rest, others) = match allowed {
            Some(_) => (at(3) + at(4), at(6) + at(7)),
            None => (at(3), 0),
        };
        idle += rest;
        total += rest + at(0) + at(1) + at(2) + at(5) + others;
        count += 1;
    }
    (idle, total, count)
}

/// The ticks of every CPU, as [`ticks`] without a list.
pub(crate) fn all_ticks(files: &dyn Files) -> (u64, u64, usize) {
    ticks(&files.read("/proc/stat"), None)
}

/// The ticks of the CPUs the server may use: affinity (a cpuset) pins it to
/// some, and idle ones outside are of no use to it.
pub(crate) fn allowed_ticks(files: &dyn Files) -> (u64, u64, usize) {
    let status = files.read("/proc/self/status");
    let allowed = status
        .lines()
        .find_map(|line| line.strip_prefix("Cpus_allowed_list:"))
        .and_then(|list| cpu_list(list.trim()));
    let stat = files.read("/proc/stat");
    allowed
        .as_ref()
        .map(|allowed| ticks(&stat, Some(allowed)))
        .filter(|(_, _, count)| *count > 0)
        .unwrap_or_else(|| ticks(&stat, None))
}

/// One reading of the processors the server may use.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Cpu {
    idle: u64,
    total: u64,
    count: usize,
    own: Limit,
}

/// `None` where `/proc/stat` says nothing.
pub(crate) fn cpu(files: &dyn Files) -> Option<Cpu> {
    let (idle, total, count) = allowed_ticks(files);
    let cgroup = server(files, &root(files));
    (count > 0).then(|| Cpu {
        idle,
        total,
        count,
        own: cpu_limit(files, cgroup.as_deref()),
    })
}

/// The share of the processors that was busy between two readings `elapsed_ms`
/// apart, and how many the server has: under a quota, shares of the quota.
pub(crate) fn utilization(before: &Cpu, after: &Cpu, elapsed_ms: i64) -> (Option<f64>, usize) {
    let host = (before.count == after.count
        && after.total > before.total
        && after.idle >= before.idle)
        .then(|| {
            let idle = (after.idle - before.idle) as f64 / (after.total - before.total) as f64;
            (1.0 - idle).clamp(0.0, 1.0)
        });
    let Some(quota) = after.own.quota else {
        return (host, after.count);
    };
    let capacity = quota.min(after.count as f64);
    let elapsed = elapsed_ms as f64 * 1000.0;
    let own_idle = before
        .own
        .usage
        .zip(after.own.usage)
        .filter(|_| elapsed > 0.0)
        .map(|(then, now)| capacity - (now as f64 - then as f64) / elapsed);
    // Agents can run in cgroups beside the server's, so a busy machine counts.
    let host_idle = host.map(|busy| after.count as f64 * (1.0 - busy));
    let idle = match (own_idle, host_idle) {
        (Some(own), Some(host)) => Some(own.min(host)),
        (own, host) => own.or(host),
    };
    let busy = idle.map(|idle| (1.0 - idle / capacity).clamp(0.0, 1.0));
    (busy, (capacity.floor() as usize).max(1))
}

/// All and available memory, from the machine's `total` and `available` and the
/// cgroup's `memory.max`. `agents` is the slice of the agents, when there is
/// one: outside the server's cgroup they use the machine's memory, not the
/// server's.
pub(crate) fn memory(
    files: &dyn Files,
    agents: Option<&str>,
    total: u64,
    available: u64,
) -> (u64, u64) {
    let root = root(files);
    let Some(cgroup) = server(files, &root) else {
        return (total, available.min(total));
    };
    let outside = agents
        .is_some_and(|slice| !format!("{root}{slice}/").starts_with(&format!("{cgroup}/")));
    let number = |name: &str| {
        let text = files.read(&format!("{cgroup}/{name}"));
        text.trim().parse::<u64>().ok()
    };
    // Without the usage, a capped total would read as a nearly empty cgroup.
    let capped = (!outside)
        .then(|| number("memory.max").zip(number("memory.current")))
        .flatten();
    let Some((max, current)) = capped else {
        return (total, available.min(total));
    };
    let total = total.min(max);
    // Page cache the kernel takes back before the limit is hit.
    let stat = files.read(&format!("{cgroup}/memory.stat"));
    let reclaimable = field(&stat, "inactive_file ").unwrap_or(0);
    let free = max.saturating_sub(current.saturating_sub(reclaimable));
    (total, available.min(free).min(total))
}
