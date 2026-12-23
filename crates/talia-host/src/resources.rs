//! `server.getHostResources` (upstream `resourceTelemetry/HostResources.ts`).

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Value, json};
use talia_agent_scope::AgentScopes;
use talia_app::{RpcError, Want};
use talia_prims::Clock;
use tokio::sync::Mutex;

use crate::mounts;
use crate::source::{Figures, Mounts, Source};

/// How long the processor is watched for one reading.
const CPU_WINDOW: Duration = Duration::from_millis(200);
/// How long an answer holds for whoever asks again.
const KEPT_FOR: Duration = Duration::from_secs(5);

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
fn disks(table: &Mounts, base: &Path) -> Vec<Value> {
    let directories = [base.to_owned(), base.join("worktrees")].map(|directory| {
        let resolved = fs::canonicalize(&directory).unwrap_or(directory);
        resolved.to_string_lossy().into_owned()
    });
    let mut mounts = match table {
        Mounts::Linux(mount_info) => mounts::linux(mount_info, &directories),
        Mounts::Mac(output) => mounts::darwin(output, &directories),
    };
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
            let mut disk = json!({"mount": mount.mount});
            if let Some(label) = mount.label {
                disk["label"] = label.into();
            }
            disk["freeBytes"] = free.into();
            disk["totalBytes"] = total.into();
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
    source: Source,
    agents: Option<Want<AgentScopes>>,
    /// The last answer, and until when on the monotonic clock it holds. Locked
    /// while one is read, so that everybody who asks meanwhile gets that one.
    last: Mutex<Option<(Duration, Value)>>,
}

impl Resources {
    pub(crate) fn new(agents: Want<AgentScopes>) -> Self {
        Self {
            agents: Some(agents),
            ..Self::of(Source::here("/".into()))
        }
    }

    pub(crate) fn of(source: Source) -> Self {
        Self {
            source,
            agents: None,
            last: Mutex::new(None),
        }
    }

    /// The control group of the agents below the root, when they have one.
    async fn slice(&self) -> Option<String> {
        let agents = AgentScopes::of(self.agents.as_ref()?);
        Some(agents.groups().await?.slice)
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
        let agents = self.slice().await;
        let (before, began) = (self.source.cpu(), clock.monotonic());
        clock.sleep(CPU_WINDOW).await;
        let elapsed = clock.monotonic().saturating_sub(began).as_millis();
        let elapsed = i64::try_from(elapsed).unwrap_or(i64::MAX);
        let figures = self
            .source
            .figures(clock, before, elapsed, agents.as_deref())
            .await
            .ok_or_else(|| RpcError::Die("The machine's memory cannot be read.".to_owned()))?;
        let now = clock.now_millis();
        let answer = tokio::task::spawn_blocking(move || snapshot(now, figures, &base))
            .await
            .map_err(crate::lost)?;
        *last = Some((clock.monotonic() + KEPT_FOR, answer.clone()));
        Ok(answer)
    }
}

/// The figures with the room of the volumes.
fn snapshot(now: i64, figures: Figures, base: &Path) -> Value {
    let disk = space(base);
    let mut snapshot = json!({
        "sampledAt": now,
        "cpuUtilization": figures.utilization,
        "cpuCount": figures.cpus,
        "availableMemoryBytes": figures.available,
        "totalMemoryBytes": figures.total,
        "diskFreeBytes": disk.map(|(free, _)| free),
        "diskTotalBytes": disk.map(|(_, total)| total),
    });
    let disks = disks(&figures.mounts, base);
    if !disks.is_empty() {
        snapshot["disks"] = disks.into();
    }
    snapshot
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
        let proc = directory.path().join("proc");
        fs::create_dir_all(proc.join("self")).expect("made");
        fs::write(proc.join("self/status"), "Cpus_allowed_list:\t0\n").expect("written");
        let meminfo = "MemTotal: 4194304 kB\nMemAvailable: 2097152 kB\n";
        fs::write(proc.join("meminfo"), meminfo).expect("written");
        let stat = proc.join("stat");
        let source = Source::here(directory.path().to_owned());
        let resources = Arc::new(Resources::of(source));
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
