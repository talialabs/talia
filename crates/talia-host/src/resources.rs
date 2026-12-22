//! `server.getHostResources` (upstream `resourceTelemetry/HostResources.ts`).

use std::fs;
use std::path::Path;
use std::sync::{Mutex, PoisonError};

use serde_json::{Value, json};
use talia_app::RpcError;

use crate::mounts;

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
    last: Mutex<Option<(u64, u64)>>,
}

impl Resources {
    pub(crate) fn new() -> Self {
        Self {
            last: Mutex::new(cpu_ticks()),
        }
    }

    /// The machine at `now`, in milliseconds since the epoch, with its volumes
    /// and the free room of the one with the server's files in `base`.
    pub(crate) fn read(&self, now: i64, base: &Path) -> Result<Value, RpcError> {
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
}
