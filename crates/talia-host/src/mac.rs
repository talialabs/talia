//! A Mac, as upstream reads it (`HostResources.ts`): `vm_stat` for the memory
//! that can be had, `sysctl` for all of it, `/sbin/mount` for the volumes
//! (`mounts.rs`), and the system's own count of busy processors, through
//! `sysinfo`, the library upstream's resource monitor uses. All of it compiles
//! everywhere and is tried on Linux with recorded output of the programs.

use std::path::PathBuf;
use std::process::Stdio;
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use sysinfo::System;
use talia_prims::Clock;

const WAIT: Duration = Duration::from_secs(1);

pub(crate) struct Mac {
    /// Stands for `/`, below which the programs are.
    root: PathBuf,
    system: Mutex<System>,
}

/// The number that `vm_stat` writes after `name`, with its full stop.
fn pages(output: &str, name: &str) -> Option<u64> {
    let line = output.lines().find_map(|line| line.strip_prefix(name))?;
    line.trim().strip_suffix('.')?.parse().ok()
}

/// The memory that can be had, from what `vm_stat` says: free, inactive and
/// speculative pages, which it does not count among the free ones.
pub(crate) fn available_memory(output: &str) -> Option<u64> {
    let (_, after) = output.split_once("page size of ")?;
    let page: u64 = after.split_once(" bytes")?.0.parse().ok()?;
    let free = pages(output, "Pages free:")?;
    let inactive = pages(output, "Pages inactive:")?;
    let speculative = pages(output, "Pages speculative:")?;
    let all = free.checked_add(inactive)?.checked_add(speculative)?;
    all.checked_mul(page).filter(|_| page > 0)
}

impl Mac {
    pub(crate) fn new(root: PathBuf) -> Self {
        Self {
            root,
            system: Mutex::new(System::new()),
        }
    }

    /// The share of the processors that was busy since the last asking, which
    /// means nothing the first time.
    pub(crate) fn busy(&self) -> Option<f64> {
        let mut system = self.system.lock().unwrap_or_else(PoisonError::into_inner);
        system.refresh_cpu_usage();
        let busy = f64::from(system.global_cpu_usage()) / 100.0;
        busy.is_finite().then(|| busy.clamp(0.0, 1.0))
    }

    /// What the program says, and nothing if it cannot be run or takes long.
    pub(crate) async fn output(&self, clock: &dyn Clock, program: &str, args: &[&str]) -> String {
        let mut command = tokio::process::Command::new(self.root.join(program));
        command
            .args(args)
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        match talia_prims::timeout(clock, WAIT, command.output()).await {
            Some(Ok(output)) if output.status.success() => {
                String::from_utf8_lossy(&output.stdout).into_owned()
            }
            _ => String::new(),
        }
    }

    /// All the memory and what of it can be had, in bytes.
    pub(crate) async fn memory(&self, clock: &dyn Clock) -> Option<(u64, u64)> {
        let size = self
            .output(clock, "usr/sbin/sysctl", &["-n", "hw.memsize"])
            .await;
        let total: u64 = size.trim().parse().ok()?;
        let said = self.output(clock, "usr/bin/vm_stat", &[]).await;
        let available = available_memory(&said).unwrap_or_else(|| {
            let mut system = System::new();
            system.refresh_memory();
            system.free_memory()
        });
        Some((total, available.min(total)))
    }
}
