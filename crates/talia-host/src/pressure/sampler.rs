//! One reading of whether work on the machine is stalling
//! (`HostResources.ts` `samplePressure`), on Linux. Agents have a slice of
//! their own if they run in scopes; without one the PSI of the server's own
//! cgroup counts. Elsewhere the files are missing and only the disk is graded.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Map, Value, json};
use talia_agent_scope::AgentGroups;
use talia_prims::Clock;

use super::levels::{self, Level, Levels, Sample};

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

/// Free and all bytes of the volume a folder is on.
pub(crate) trait Disks: Send + Sync {
    fn space(&self, directory: &Path) -> Option<(u64, u64)>;
}

pub(crate) struct Volumes;

impl Disks for Volumes {
    fn space(&self, directory: &Path) -> Option<(u64, u64)> {
        let disk = rustix::fs::statvfs(directory).ok()?;
        let total = disk.f_blocks.saturating_mul(disk.f_frsize);
        Some((
            disk.f_bavail.saturating_mul(disk.f_frsize).min(total),
            total,
        ))
    }
}

/// An agent with all it has started.
#[derive(Clone, Debug)]
pub(crate) struct Agent {
    /// The same for the same agent at the next reading.
    pub key: String,
    pub agent: String,
    /// `None` for a process several threads share.
    pub thread_id: Option<String>,
    pub memory_bytes: u64,
    /// CPU time used so far.
    pub cpu_micros: Option<u64>,
}

#[async_trait]
pub(crate) trait Agents: Send + Sync {
    /// Their control groups, if they run in scopes.
    async fn groups(&self) -> Option<AgentGroups>;
    /// Those that run, by their processes: all, or with the `slice` of the
    /// scopes those outside it, which systemd gave no scope.
    fn read(&self, slice: Option<&str>) -> Vec<Agent>;
}

/// What a person runs in a terminal is no agent where agents have scopes, as
/// upstream; its memory counts all the same.
pub(crate) const TERMINAL: &str = "terminal";
const CGROUP_ROOT: &str = "/sys/fs/cgroup";
/// Sampling stops while nobody listens; after a longer gap a problem may have
/// cleared and returned.
const EPISODE_GAP_MS: i64 = 30_000;
const MAX_UNREAD_SAMPLES: u32 = 6;
const HEAVIEST_AGENTS: usize = 3;
const CPU_SAMPLE_MAX_AGE_MS: i64 = 30_000;
/// Below a quarter core is idle noise, not CPU overload.
const MIN_REPORTED_CPU_CORES: f64 = 0.25;
const DISK_WAIT: Duration = Duration::from_secs(1);
/// A hung network mount keeps its thread; only so many may be out at once.
const MAX_DISK_PROBES: usize = 2;
const KINDS: [&str; 4] = ["memory", "disk", "cpu", "io"];

#[derive(Clone, Copy, Debug)]
struct Limit {
    /// CPUs the cgroup's `cpu.max` allows.
    quota: Option<f64>,
    /// The cgroup's `usage_usec`.
    usage: Option<u64>,
}

#[derive(Clone, Debug)]
struct Cpu {
    idle: u64,
    total: u64,
    count: usize,
    own: Limit,
    /// Cgroups above the server's that have a `cpu.max`.
    ancestors: BTreeMap<String, Limit>,
    at: i64,
}

#[derive(Default)]
struct State {
    levels: Levels,
    severe_since: BTreeMap<&'static str, i64>,
    last_sampled: Option<i64>,
    /// Samples in a row in which a kind could not be read, as [`KINDS`].
    unread: [u32; 4],
    host_cpu: Option<Cpu>,
    agent_cpu: Option<(i64, HashMap<String, u64>)>,
}

pub(crate) struct Sampler {
    files: Arc<dyn Files>,
    disks: Arc<dyn Disks>,
    agents: Arc<dyn Agents>,
    disk_probes: Arc<AtomicUsize>,
    state: tokio::sync::Mutex<State>,
}

/// The number after `name` at the start of a line.
fn field(text: &str, name: &str) -> Option<u64> {
    let line = text.lines().find_map(|line| line.strip_prefix(name))?;
    line.split_ascii_whitespace().next()?.parse().ok()
}

/// A PSI file's `some` or `full` average over 10 or 60 seconds, in percent.
fn psi(text: &str, kind: &str, window: &str) -> Option<f64> {
    let line = text
        .lines()
        .find(|line| line.split(' ').next() == Some(kind))?;
    let value = line
        .split_ascii_whitespace()
        .find_map(|field| field.strip_prefix(window)?.strip_prefix('='))?;
    value.parse().ok()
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

/// The share of CPU time idle between two readings. A cgroup at its quota has
/// none left however idle the host is.
fn idle_between(before: Option<&Cpu>, after: Option<&Cpu>) -> Option<f64> {
    let (before, after) = before.zip(after)?;
    if after.at - before.at > CPU_SAMPLE_MAX_AGE_MS
        || before.count != after.count
        || after.total <= before.total
        || after.idle < before.idle
    {
        return None;
    }
    let elapsed = (after.at - before.at) as f64 * 1000.0;
    let idle_under = |earlier: Option<&Limit>, limit: &Limit| {
        let used = limit
            .usage
            .zip(earlier.and_then(|earlier| earlier.usage))
            .map(|(now, then)| now as f64 - then as f64);
        match (limit.quota, used) {
            (Some(quota), Some(used)) if elapsed > 0.0 => {
                1.0 - used / elapsed / quota.min(after.count as f64)
            }
            _ => 1.0,
        }
    };
    let host = (after.idle - before.idle) as f64 / (after.total - before.total) as f64;
    let idle = after
        .ancestors
        .iter()
        .map(|(path, limit)| idle_under(before.ancestors.get(path), limit))
        .fold(
            host.min(idle_under(Some(&before.own), &after.own)),
            f64::min,
        );
    Some(idle.max(0.0))
}

/// Up to about an eighth coarser, so ordinary growth does not push an update
/// every sample.
fn round_coarsely(bytes: u64) -> u64 {
    if bytes == 0 {
        return 0;
    }
    let step = 1u64 << bytes.ilog2().saturating_sub(3).max(20);
    bytes.div_ceil(step).saturating_mul(step)
}

/// Half a core below two cores, whole cores above.
fn round_cores(cores: f64) -> f64 {
    if !cores.is_finite() || cores < MIN_REPORTED_CPU_CORES {
        0.0
    } else if cores < 2.0 {
        (cores * 2.0 + 0.5).floor() / 2.0
    } else {
        (cores + 0.5).floor()
    }
}

/// Ranked by exact size: rounding first would tie close agents.
fn heaviest(mut agents: Vec<(Agent, Option<f64>)>, by_cpu: bool) -> Vec<Value> {
    if by_cpu {
        agents.retain(|(_, cores)| cores.is_some_and(|cores| cores >= MIN_REPORTED_CPU_CORES));
        agents.sort_by(|a, b| b.1.unwrap_or(0.0).total_cmp(&a.1.unwrap_or(0.0)));
    } else {
        agents.retain(|(agent, _)| agent.memory_bytes > 0);
        agents.sort_by_key(|(agent, _)| std::cmp::Reverse(agent.memory_bytes));
    }
    agents
        .into_iter()
        .take(HEAVIEST_AGENTS)
        .map(|(agent, cores)| {
            json!({
                "threadId": agent.thread_id,
                "agent": agent.agent,
                "memoryBytes": round_coarsely(agent.memory_bytes),
                "cpuCores": cores.map(round_cores),
            })
        })
        .collect()
}

impl Sampler {
    pub(crate) fn new(
        files: Arc<dyn Files>,
        disks: Arc<dyn Disks>,
        agents: Arc<dyn Agents>,
    ) -> Self {
        Self {
            files,
            disks,
            agents,
            disk_probes: Arc::default(),
            state: tokio::sync::Mutex::default(),
        }
    }

    /// Where `/proc/self/mountinfo` mounts cgroup v2.
    fn cgroup_root(&self) -> String {
        let mounts = self.files.read("/proc/self/mountinfo");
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

    /// The server's own cgroup, which is `/` inside a container. Version 2 only.
    fn server_cgroup(&self, root: &str) -> Option<String> {
        let groups = self.files.read("/proc/self/cgroup");
        let path = groups
            .lines()
            .find_map(|line| line.strip_prefix("0::"))
            .filter(|path| path.starts_with('/'))?;
        Some(format!("{root}{}", path.strip_suffix('/').unwrap_or(path)))
    }

    fn limit(&self, cgroup: Option<&str>) -> Limit {
        let max = cgroup.and_then(|cgroup| {
            let text = self.files.read(&format!("{cgroup}/cpu.max"));
            let (quota, period) = text.trim().split_once(' ')?;
            Some(quota.parse::<u64>().ok()? as f64 / period.parse::<u64>().ok()? as f64)
        });
        let usage = cgroup.filter(|_| max.is_some()).and_then(|cgroup| {
            field(
                &self.files.read(&format!("{cgroup}/cpu.stat")),
                "usage_usec ",
            )
        });
        Limit { quota: max, usage }
    }

    /// The CPUs the server may use, and what its own cgroup and those above it
    /// have used of their quotas.
    fn server_cpu(&self, root: &str, cgroup: Option<&str>, at: i64) -> Cpu {
        let status = self.files.read("/proc/self/status");
        let allowed = status
            .lines()
            .find_map(|line| line.strip_prefix("Cpus_allowed_list:"))
            .and_then(|list| cpu_list(list.trim()));
        let stat = self.files.read("/proc/stat");
        let pinned = allowed
            .as_ref()
            .map(|allowed| ticks(&stat, Some(allowed)))
            .filter(|(_, _, count)| *count > 0);
        let (idle, total, count) = pinned.unwrap_or_else(|| ticks(&stat, None));
        let mut ancestors = BTreeMap::new();
        let mut parent = cgroup.and_then(|cgroup| cgroup.rsplit_once('/'));
        while let Some((path, _)) = parent.filter(|(path, _)| path.len() >= root.len()) {
            let limit = self.limit(Some(path));
            if limit.quota.is_some() {
                ancestors.insert(path.to_owned(), limit);
            }
            parent = path.rsplit_once('/');
        }
        Cpu {
            idle,
            total,
            count,
            own: self.limit(cgroup),
            ancestors,
            at,
        }
    }

    /// The share of memory the tightest limit of the server's cgroup and those
    /// above it leaves. `(limited, share)`.
    fn cgroup_memory(&self, cgroup: &str, root: &str) -> (bool, Option<f64>) {
        let read = |path: &str, name: &str| self.files.read(&format!("{path}/{name}"));
        let limit = |text: String| match text.trim().parse::<f64>() {
            Ok(value) if value >= 0.0 => value,
            _ => f64::INFINITY,
        };
        let (mut limited, mut lowest) = (false, None::<f64>);
        let mut path = cgroup;
        while path.len() >= root.len() {
            let most = limit(read(path, "memory.high")).min(limit(read(path, "memory.max")));
            if most.is_finite() {
                limited = true;
                if most == 0.0 {
                    return (true, Some(0.0));
                }
                let Ok(current) = read(path, "memory.current").trim().parse::<f64>() else {
                    return (true, None);
                };
                let inactive = field(&read(path, "memory.stat"), "inactive_file ").unwrap_or(0);
                let share = (most - (current - inactive as f64).max(0.0)).max(0.0) / most;
                lowest = Some(lowest.map_or(share, |lowest| lowest.min(share)));
            }
            match path.rsplit_once('/') {
                Some((above, _)) if path != root => path = above,
                _ => break,
            }
        }
        (limited, lowest)
    }

    /// The agents by their processes, see [`Agents::read`].
    async fn by_process(&self, slice: Option<String>) -> Vec<Agent> {
        let agents = Arc::clone(&self.agents);
        let read = tokio::task::spawn_blocking(move || agents.read(slice.as_deref()));
        read.await.unwrap_or_default()
    }

    /// What each agent in a scope uses.
    fn in_scopes(&self, root: &str, groups: &AgentGroups) -> Vec<Agent> {
        let read = |path: &str, name: &str| self.files.read(&format!("{root}{path}/{name}"));
        let used = groups.scopes.iter().map(|scope| Agent {
            key: scope.path.clone(),
            agent: scope.agent.clone(),
            thread_id: scope.thread.clone(),
            memory_bytes: read(&scope.path, "memory.current")
                .trim()
                .parse()
                .unwrap_or(0),
            cpu_micros: field(&read(&scope.path, "cpu.stat"), "usage_usec "),
        });
        used.collect()
    }

    /// Whether the agents' slice is well below its limit but for the page
    /// cache, which the kernel gives back.
    fn has_headroom(&self, slice: &str) -> bool {
        let read = |name: &str| self.files.read(&format!("{slice}/{name}"));
        let limit = |name: &str| match read(name).trim() {
            "max" => f64::INFINITY,
            // JavaScript's `Number("")`.
            "" => 0.0,
            other => other.parse().unwrap_or(f64::NAN),
        };
        let (high, max) = (limit("memory.high"), limit("memory.max"));
        // `Math.min` gives NaN if one is; `f64::min` the other.
        if high.is_nan() || max.is_nan() {
            return false;
        }
        let limit = high.min(max);
        let current = read("memory.current").trim().parse::<f64>().ok();
        let inactive = field(&read("memory.stat"), "inactive_file ");
        let used = current.zip(inactive).map(|(all, cache)| all - cache as f64);
        limit > 0.0
            && limit.is_finite()
            && used.is_some_and(|used| used / limit < 1.0 - levels::SHORT_MEMORY_SHARE)
    }

    /// The volume under the most pressure of those `directories` are on.
    async fn disk(
        &self,
        clock: &dyn Clock,
        directories: &[PathBuf],
        previous: Level,
    ) -> Option<(u64, u64)> {
        let mut chosen: Option<(u64, u64)> = None;
        for directory in directories {
            if self.disk_probes.load(Ordering::SeqCst) >= MAX_DISK_PROBES {
                break;
            }
            self.disk_probes.fetch_add(1, Ordering::SeqCst);
            let (disks, out) = (Arc::clone(&self.disks), Arc::clone(&self.disk_probes));
            let directory = directory.clone();
            let probe = tokio::task::spawn_blocking(move || {
                let space = disks.space(&directory);
                out.fetch_sub(1, Ordering::SeqCst);
                space
            });
            let space = talia_prims::timeout(clock, DISK_WAIT, probe).await;
            let Some(volume) = space.and_then(Result::ok).flatten() else {
                continue;
            };
            let rank = |(free, total)| levels::disk_level(previous, free, total);
            if chosen.is_none_or(|best| {
                rank(volume) > rank(best) || (rank(volume) == rank(best) && volume.0 < best.0)
            }) {
                chosen = Some(volume);
            }
        }
        chosen
    }

    /// `HostPressure` as it is now, with `directories` holding the server's
    /// data.
    pub(crate) async fn sample(&self, clock: &dyn Clock, directories: &[PathBuf]) -> Value {
        let mut state = self.state.lock().await;
        let previous = state.levels;
        let read = |path: &str| self.files.read(path);
        let root = self.cgroup_root();
        let groups = self.agents.groups().await;
        let slice = groups.as_ref().map(|it| format!("{root}{}", it.slice));
        let server = self.server_cgroup(&root);
        // Agents in a slice of their own do not count in the server's.
        let shared = server.as_ref().filter(|_| slice.is_none());
        // Those that systemd gave no scope do, and its limit is theirs.
        let beside = match &groups {
            Some(groups) => self.by_process(Some(groups.slice.clone())).await,
            None => Vec::new(),
        };
        let limiting = server
            .as_ref()
            .filter(|_| slice.is_none() || !beside.is_empty());
        let of_slice = |name: &str| match &slice {
            Some(slice) => read(&format!("{slice}/{name}")),
            None => String::new(),
        };
        let of_server = |name: &str| match shared {
            Some(server) => read(&format!("{server}/{name}")),
            None => String::new(),
        };
        let first_of = |texts: [&dyn Fn() -> String; 3]| {
            texts
                .into_iter()
                .map(|text| text())
                .find(|text| !text.is_empty())
                .unwrap_or_default()
        };
        let memory_psi = first_of([
            &|| of_server("memory.pressure"),
            &|| read("/proc/pressure/memory"),
            &String::new,
        ]);
        let cpu_psi = read("/proc/pressure/cpu");
        // Host I/O PSI counts threads idling on io_uring as stalled.
        let io_psi = first_of([
            &|| match slice {
                Some(_) => of_slice("io.pressure"),
                None => of_server("io.pressure"),
            },
            &|| read(&format!("{root}/io.pressure")),
            &|| read("/proc/pressure/io"),
        ]);
        let (limited, group_share) = match limiting {
            Some(server) => self.cgroup_memory(server, &root),
            None => (false, None),
        };
        let meminfo = read("/proc/meminfo");
        let host_share = field(&meminfo, "MemAvailable:")
            .zip(field(&meminfo, "MemTotal:").filter(|total| *total > 0))
            .map(|(free, total)| free as f64 / total as f64);
        let memory_available_share = match (group_share, host_share) {
            (None, _) if limited => None,
            (Some(group), Some(host)) => Some(group.min(host)),
            (group, host) => group.or(host),
        };
        let cpu_some = psi(&cpu_psi, "some", "avg60");
        let load_per_cpu = cpu_some
            .is_none()
            .then(|| read("/proc/loadavg"))
            .and_then(|text| text.split(' ').next()?.parse::<f64>().ok())
            .map(|load| {
                let cpus = std::thread::available_parallelism().map_or(1, usize::from);
                load / cpus as f64
            });
        // Host PSI also counts tasks a cgroup outside the server's holds back,
        // so a level it would raise is checked against the server's own CPUs.
        let group =
            cpu_some.is_some_and(|some| levels::cpu_psi_level(previous.cpu, some) != Level::None);
        let now = clock.now_millis();
        let mut host_cpu = if load_per_cpu.is_some() {
            let (idle, total, count) = ticks(&read("/proc/stat"), None);
            let own = Limit {
                quota: None,
                usage: None,
            };
            Some(Cpu {
                idle,
                total,
                count,
                own,
                ancestors: BTreeMap::new(),
                at: now,
            })
        } else {
            group.then(|| self.server_cpu(&root, server.as_deref(), now))
        };
        let mut cpu_idle = idle_between(state.host_cpu.as_ref(), host_cpu.as_ref());
        if group && cpu_idle.is_none() {
            // No recent reading to compare with: take a second one now.
            clock.sleep(Duration::from_millis(200)).await;
            let later = self.server_cpu(&root, server.as_deref(), clock.now_millis());
            cpu_idle = idle_between(host_cpu.as_ref(), Some(&later));
            host_cpu = Some(later);
        }
        state.host_cpu = host_cpu;

        let disk = self.disk(clock, directories, previous.disk).await;
        let sample = Sample {
            memory_some: psi(&memory_psi, "some", "avg10"),
            memory_full: psi(&memory_psi, "full", "avg10"),
            agents_memory_full: psi(&of_slice("memory.pressure"), "full", "avg10"),
            memory_available_share,
            cpu_some,
            io_full: psi(&io_psi, "full", "avg60"),
            load_per_cpu,
            cpu_idle,
            disk,
        };
        let unread = [
            sample.memory_some.is_none()
                && sample.memory_full.is_none()
                && sample.agents_memory_full.is_none(),
            disk.is_none(),
            cpu_some.is_none() && (load_per_cpu.is_none() || cpu_idle.is_none()),
            sample.io_full.is_none(),
        ];
        for (count, unread) in state.unread.iter_mut().zip(unread) {
            *count = if unread { *count + 1 } else { 0 };
        }
        let mut next = levels::next_levels(previous, &sample);
        // Agents that only wait for their page cache are not short of memory.
        let plenty = |share: f64| share >= levels::SHORT_MEMORY_SHARE;
        if next.memory == Level::Elevated
            && sample.agents_memory_full.is_some()
            && sample.memory_available_share.is_some_and(plenty)
            && slice.as_ref().is_some_and(|slice| self.has_headroom(slice))
        {
            next.memory = Level::None;
        }
        // A vanished file or mount must not leave a warning up for ever.
        let [memory, on_disk, cpu, io] = state.unread.map(|count| count >= MAX_UNREAD_SAMPLES);
        for (stale, level) in [
            (memory, &mut next.memory),
            (on_disk, &mut next.disk),
            (cpu, &mut next.cpu),
            (io, &mut next.io),
        ] {
            if stale {
                *level = Level::None;
            }
        }
        state.levels = next;

        let now = clock.now_millis();
        let unwatched = state
            .last_sampled
            .replace(now)
            .is_none_or(|before| now - before > EPISODE_GAP_MS);
        let graded = [next.memory, next.disk, next.cpu, next.io];
        let mut since = BTreeMap::new();
        let mut since_json = Map::new();
        for (kind, level) in KINDS.into_iter().zip(graded) {
            if level == Level::Severe {
                let began = state.severe_since.get(kind).copied();
                let began = began.filter(|_| !unwatched).unwrap_or(now);
                since.insert(kind, began);
                since_json.insert(kind.to_owned(), json!(began));
            }
        }
        state.severe_since = since;

        let agents = match &groups {
            Some(groups) => {
                let beside = beside.into_iter().filter(|it| it.agent != TERMINAL);
                self.in_scopes(&root, groups)
                    .into_iter()
                    .chain(beside)
                    .collect()
            }
            None => self.by_process(None).await,
        };
        let used: HashMap<String, u64> = agents
            .iter()
            .filter_map(|agent| Some((agent.key.clone(), agent.cpu_micros?)))
            .collect();
        let before = state.agent_cpu.replace((now, used));
        let strained = next.memory != Level::None || next.cpu != Level::None;
        let agents = match strained {
            false => Vec::new(),
            true => agents
                .into_iter()
                .map(|agent| {
                    let cores = before
                        .as_ref()
                        .filter(|(at, _)| now > *at && now - at <= CPU_SAMPLE_MAX_AGE_MS)
                        .and_then(|(at, used)| {
                            let spent = agent.cpu_micros?.saturating_sub(*used.get(&agent.key)?);
                            Some(spent as f64 / ((now - at) as f64 * 1000.0))
                        });
                    (agent, cores)
                })
                .collect(),
        };

        let mut pressure = Map::new();
        for (kind, level) in next.to_json() {
            pressure.insert(kind.to_owned(), level);
        }
        let free = disk
            .filter(|_| next.disk != Level::None)
            .map(|(free, _)| round_coarsely(free));
        pressure.insert("diskFreeBytes".to_owned(), json!(free));
        let by_cpu = next.cpu > next.memory;
        pressure.insert(
            "heaviestAgents".to_owned(),
            Value::Array(heaviest(agents, by_cpu)),
        );
        pressure.insert("severeSince".to_owned(), Value::Object(since_json));
        Value::Object(pressure)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_and_cores_are_rounded_coarsely() {
        assert_eq!(round_coarsely(0), 0);
        assert_eq!(round_coarsely(1), 1 << 20);
        assert_eq!(round_coarsely(9 << 30), 9 << 30);
        assert_eq!(round_coarsely((9 << 30) + 1), 10 << 30);
        assert_eq!(round_cores(0.2), 0.0);
        assert_eq!(round_cores(1.3), 1.5);
        assert_eq!(round_cores(2.5), 3.0);
    }
}
