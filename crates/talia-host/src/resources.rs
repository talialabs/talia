//! `server.getHostResources` (upstream `resourceTelemetry/HostResources.ts`).

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Value, json};
use talia_app::RpcError;
use talia_prims::Clock;
use tokio::sync::Mutex;

use crate::mounts;

/// How long the processor is watched for one reading.
const CPU_WINDOW: Duration = Duration::from_millis(200);
/// How long an answer holds for whoever asks again.
const KEPT_FOR: Duration = Duration::from_secs(5);

/// Idle and all CPU ticks of the machine so far.
fn cpu_ticks(stat: &Path) -> Option<(u64, u64)> {
    let stat = fs::read_to_string(stat).ok()?;
    let line = stat.lines().next()?.strip_prefix("cpu ")?;
    // user nice system idle iowait irq softirq steal
    let ticks: Vec<u64> = line
        .split_ascii_whitespace()
        .take(8)
        .filter_map(|field| field.parse().ok())
        .collect();
    let idle = ticks.get(3)? + ticks.get(4)?;
    Some((idle, ticks.iter().sum()))
}

/// The share of the ticks between two readings that were not idle.
fn utilization((idle, all): (u64, u64), (idle_now, all_now): (u64, u64)) -> Option<f64> {
    let spent = all_now.checked_sub(all).filter(|spent| *spent > 0)?;
    // The count of waiting for a disk can go back.
    let idle = idle_now.checked_sub(idle)?;
    Some((1.0 - idle as f64 / spent as f64).clamp(0.0, 1.0))
}

fn memory(meminfo: &str, name: &str) -> Option<u64> {
    let line = meminfo.lines().find_map(|line| line.strip_prefix(name))?;
    let kibibytes: u64 = line.split_ascii_whitespace().next()?.parse().ok()?;
    Some(kibibytes * 1024)
}

/// How many volumes are reported.
const MAX_DISKS: usize = 16;

/// Free and all bytes of the volume that `path` is on.
fn space(path: &Path) -> Option<(u64, u64)> {
    let disk = rustix::fs::statvfs(path).ok()?;
    Some((
        disk.f_bavail.saturating_mul(disk.f_frsize),
        disk.f_blocks.saturating_mul(disk.f_frsize),
    ))
}

/// The machine's volumes: those with the server's files first, then the
/// largest.
fn disks(base: &Path) -> Vec<Value> {
    let directories = [base.to_owned(), base.join("worktrees")].map(|directory| {
        let resolved = fs::canonicalize(&directory).unwrap_or(directory);
        resolved.to_string_lossy().into_owned()
    });
    let mount_info = fs::read_to_string("/proc/self/mountinfo").unwrap_or_default();
    let mut mounts = mounts::linux(&mount_info, &directories);
    mounts.sort_by_key(|mount| !mount.holds_server);
    mounts.truncate(MAX_DISKS);
    let mut disks: Vec<(mounts::Mount, u64, u64)> = mounts
        .into_iter()
        .filter_map(|mount| {
            let (free, total) = space(Path::new(&mount.mount)).filter(|(_, total)| *total > 0)?;
            Some((mount, free, total))
        })
        .collect();
    disks.sort_by(|(a, _, a_total), (b, _, b_total)| {
        (!a.holds_server, b_total, &a.mount).cmp(&(!b.holds_server, a_total, &b.mount))
    });
    disks
        .into_iter()
        .map(|(mount, free, total)| {
            let mut disk = json!({
                "mount": mount.mount,
                "freeBytes": free,
                "totalBytes": total,
            });
            if mount.holds_server {
                disk["isT3Storage"] = true.into();
            }
            if mount.wsl_drive {
                disk["isWslDrive"] = true.into();
            }
            disk
        })
        .collect()
}

pub(crate) struct Resources {
    stat: PathBuf,
    /// The last answer, and until when on the monotonic clock it holds. Locked
    /// while one is read, so that everybody who asks meanwhile gets that one.
    last: Mutex<Option<(Duration, Value)>>,
}

impl Resources {
    pub(crate) fn new() -> Self {
        Self::of("/proc/stat".into())
    }

    fn of(stat: PathBuf) -> Self {
        Self {
            stat,
            last: Mutex::new(None),
        }
    }

    /// The machine, with its volumes and the free room of the one with the
    /// server's files in `base`. Takes [`CPU_WINDOW`], unless an answer is
    /// still held.
    pub(crate) async fn read(&self, clock: &dyn Clock, base: PathBuf) -> Result<Value, RpcError> {
        let mut last = self.last.lock().await;
        if let Some((until, answer)) = &*last
            && clock.monotonic() < *until
        {
            return Ok(answer.clone());
        }
        let before = cpu_ticks(&self.stat);
        clock.sleep(CPU_WINDOW).await;
        let used = before
            .zip(cpu_ticks(&self.stat))
            .and_then(|(before, after)| utilization(before, after));
        let now = clock.now_millis();
        let answer = tokio::task::spawn_blocking(move || snapshot(now, used, &base))
            .await
            .map_err(crate::lost)??;
        *last = Some((clock.monotonic() + KEPT_FOR, answer.clone()));
        Ok(answer)
    }
}

/// All but the processor's share, which is `utilization`.
fn snapshot(now: i64, utilization: Option<f64>, base: &Path) -> Result<Value, RpcError> {
    let unread = || RpcError::Die("Host resources are only read on Linux.".to_owned());
    let meminfo = fs::read_to_string("/proc/meminfo").map_err(|_| unread())?;
    let total = memory(&meminfo, "MemTotal:").ok_or_else(unread)?;
    let available = memory(&meminfo, "MemAvailable:").ok_or_else(unread)?;

    let disk = space(base);
    let mut snapshot = json!({
        "sampledAt": now,
        "cpuUtilization": utilization,
        "cpuCount": std::thread::available_parallelism().map_or(0, usize::from),
        "availableMemoryBytes": available,
        "totalMemoryBytes": total,
        "diskFreeBytes": disk.map(|(free, _)| free),
        "diskTotalBytes": disk.map(|(_, total)| total),
    });
    let disks = disks(base);
    if !disks.is_empty() {
        snapshot["disks"] = disks.into();
    }
    Ok(snapshot)
}

#[cfg(test)]
#[cfg(target_os = "linux")]
mod tests {
    use std::sync::Arc;

    use talia_prims::ManualClock;

    use super::*;

    /// Upstream's answers, recorded by `tests/upstream/make-load.mjs`.
    const EXPECTED: &str = include_str!("../tests/upstream/expected/load.json");

    fn ask(
        resources: &Arc<Resources>,
        clock: &ManualClock,
    ) -> tokio::task::JoinHandle<Result<Value, RpcError>> {
        let (resources, clock) = (Arc::clone(resources), clock.clone());
        tokio::spawn(async move { resources.read(&clock, std::env::temp_dir()).await })
    }

    #[tokio::test]
    async fn the_processor_is_read_as_upstream_reads_it() {
        let directory = tempfile::tempdir().expect("a folder");
        let stat = directory.path().join("stat");
        let resources = Arc::new(Resources::of(stat.clone()));
        let clock = ManualClock::default();
        let askings: Vec<Value> = serde_json::from_str(EXPECTED).expect("JSON");
        for asking in askings {
            let text = |key: &str| asking[key].as_str().expect("a reading").to_owned();
            clock
                .set_millis(asking["at"].as_i64().expect("a time"))
                .await;
            fs::write(&stat, text("before")).expect("written");
            let first = ask(&resources, &clock);
            clock.advance(Duration::ZERO).await;
            // Whoever asks while it is read waits for that reading.
            let second = ask(&resources, &clock);
            clock.advance(Duration::ZERO).await;
            fs::write(&stat, text("after")).expect("written");
            if clock.sleepers() > 0 {
                assert_eq!(clock.sleepers(), 1);
                clock.advance(CPU_WINDOW).await;
            }
            for answer in [first, second] {
                let answer = answer.await.expect("asked").expect("read");
                assert_eq!(answer["sampledAt"], asking["sampledAt"], "{asking}");
                assert_eq!(
                    answer["cpuUtilization"].as_f64(),
                    asking["cpuUtilization"].as_f64(),
                    "{asking}"
                );
            }
        }
    }
}
