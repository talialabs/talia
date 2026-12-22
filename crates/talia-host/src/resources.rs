//! `server.getHostResources` (upstream `resourceTelemetry/HostResources.ts`).
//! Of the volumes only the one with talia's state is named; upstream lists all.

use std::fs;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use serde_json::{Value, json};
use talia_app::RpcError;

/// Idle and all CPU ticks of the machine so far.
fn cpu_ticks() -> Option<(u64, u64)> {
    let stat = fs::read_to_string("/proc/stat").ok()?;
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

fn memory(meminfo: &str, name: &str) -> Option<u64> {
    let line = meminfo.lines().find_map(|line| line.strip_prefix(name))?;
    let kibibytes: u64 = line.split_ascii_whitespace().next()?.parse().ok()?;
    Some(kibibytes * 1024)
}

/// The highest directory on the same file system.
fn mount_of(directory: &Path) -> Option<PathBuf> {
    let directory = fs::canonicalize(directory).ok()?;
    let device = fs::metadata(&directory).ok()?.dev();
    let same = |path: &&Path| fs::metadata(path).is_ok_and(|found| found.dev() == device);
    let mount = directory.ancestors().take_while(same).last()?;
    Some(mount.to_owned())
}

pub(crate) struct Resources {
    last: Mutex<Option<(u64, u64)>>,
}

impl Resources {
    pub(crate) fn new() -> Self {
        Self {
            last: Mutex::new(cpu_ticks()),
        }
    }

    /// The machine at `now`, in milliseconds since the epoch, with the disk
    /// that `state` is on.
    pub(crate) fn read(&self, now: i64, state: &Path) -> Result<Value, RpcError> {
        let unread = || RpcError::Die("Host resources are only read on Linux.".to_owned());
        let meminfo = fs::read_to_string("/proc/meminfo").map_err(|_| unread())?;
        let total = memory(&meminfo, "MemTotal:").ok_or_else(unread)?;
        let available = memory(&meminfo, "MemAvailable:").ok_or_else(unread)?;

        let next = cpu_ticks();
        let mut last = self.last.lock().unwrap_or_else(PoisonError::into_inner);
        let utilization = (*last)
            .zip(next)
            .and_then(|((idle, all), (idle_now, all_now))| {
                let spent = all_now.checked_sub(all).filter(|spent| *spent > 0)?;
                let idle = idle_now.saturating_sub(idle);
                Some((1.0 - idle as f64 / spent as f64).clamp(0.0, 1.0))
            });
        *last = next;

        let disk = rustix::fs::statvfs(state).ok().map(|disk| {
            (
                disk.f_bavail.saturating_mul(disk.f_frsize),
                disk.f_blocks.saturating_mul(disk.f_frsize),
            )
        });
        let mut snapshot = json!({
            "sampledAt": now,
            "cpuUtilization": utilization,
            "cpuCount": std::thread::available_parallelism().map_or(0, usize::from),
            "availableMemoryBytes": available,
            "totalMemoryBytes": total,
            "diskFreeBytes": disk.map(|(free, _)| free),
            "diskTotalBytes": disk.map(|(_, total)| total),
        });
        if let (Some((free, total)), Some(mount)) = (disk, mount_of(state)) {
            snapshot["disks"] = json!([{
                "mount": mount.to_string_lossy(),
                "freeBytes": free,
                "totalBytes": total,
                "isT3Storage": true,
            }]);
        }
        Ok(snapshot)
    }
}
