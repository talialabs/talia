//! What the servers of one machine tell each other about provider updates
//! (`providerMaintenanceCommandCoordinator.ts`), with locks made as
//! `proper-lockfile` makes them: folders whose time their holder keeps new. T3
//! Code looks in the same place. There is a lock for each installation, so that
//! two servers do not replace it at once, and a lease for each server that has
//! work, so that no server updates a program that another one is using.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use talia_prims::UuidSource;
use tokio::sync::watch;

use sha2::{Digest as _, Sha256};
use talia_prims::Clock;
use tokio::task::JoinHandle;

/// A folder not renewed for this long belongs to nobody.
const STALE: Duration = Duration::from_secs(60);
const RENEW: Duration = Duration::from_secs(10);
const RETRY: Duration = Duration::from_secs(1);
/// How long after its work a server still says that it works.
const GRACE: Duration = Duration::from_secs(60);
const LEASE_RETRY: Duration = Duration::from_secs(60);
const LEASE: &str = "work-";

pub(crate) struct MachineLock {
    folder: PathBuf,
    renewing: JoinHandle<()>,
}

impl Drop for MachineLock {
    fn drop(&mut self) {
        self.renewing.abort();
        if let Err(error) = std::fs::remove_dir(&self.folder) {
            tracing::warn!(%error, "a provider update's lock was left behind");
        }
    }
}

fn locks(temporary: &Path) -> PathBuf {
    temporary.join("t3code-provider-updates")
}

/// The lock folder of `lock_key` under the temporary folder.
pub(crate) fn folder(temporary: &Path, lock_key: &str) -> PathBuf {
    let digest = Sha256::digest(lock_key.as_bytes());
    let name: String = digest
        .iter()
        .take(16)
        .map(|byte| format!("{byte:02x}"))
        .collect();
    locks(temporary).join(format!("{name}.lock"))
}

fn time_of(clock: &dyn Clock) -> SystemTime {
    UNIX_EPOCH + Duration::from_millis(u64::try_from(clock.now_millis()).unwrap_or_default())
}

fn renew(folder: &Path, at: SystemTime) -> io::Result<()> {
    std::fs::File::open(folder)?.set_modified(at)
}

fn make(folder: &Path, now: SystemTime) -> io::Result<()> {
    std::fs::create_dir(folder)?;
    renew(folder, now)
}

/// False while another holds it.
fn take(folder: &Path, now: SystemTime) -> io::Result<bool> {
    if let Some(parent) = folder.parent() {
        std::fs::create_dir_all(parent)?;
    }
    match make(folder, now) {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            let renewed = std::fs::metadata(folder).and_then(|found| found.modified());
            let stale = renewed.is_ok_and(|at| now.duration_since(at).is_ok_and(|age| age > STALE));
            Ok(stale && std::fs::remove_dir(folder).is_ok() && make(folder, now).is_ok())
        }
        Err(error) => Err(error),
    }
}

/// Waits until no other server holds it, saying so once. `None` when it cannot
/// be made at all: the update then goes on, as upstream's does.
pub(crate) async fn acquire(
    folder: PathBuf,
    clock: &Arc<dyn Clock>,
    waiting: impl FnOnce() + Send,
) -> Option<MachineLock> {
    let mut waiting = Some(waiting);
    loop {
        match take(&folder, time_of(clock.as_ref())) {
            Ok(true) => break,
            Ok(false) => {
                if let Some(waiting) = waiting.take() {
                    waiting();
                }
                clock.sleep(RETRY).await;
            }
            Err(error) => {
                tracing::warn!(%error, "no lock for this update against other servers");
                return None;
            }
        }
    }
    Some(held(folder, clock))
}

/// Keeps a folder just made new until it is dropped.
fn held(folder: PathBuf, clock: &Arc<dyn Clock>) -> MachineLock {
    let (held, clock) = (folder.clone(), Arc::clone(clock));
    let renewing = tokio::spawn(async move {
        loop {
            clock.sleep(RENEW).await;
            let now = time_of(clock.as_ref());
            // One that was taken for nobody's, as after a long sleep of the
            // machine, is made again.
            if let Err(error) = renew(&held, now).or_else(|_| make(&held, now)) {
                tracing::warn!(%error, "a provider update's lock was not renewed");
            }
        }
    });
    MachineLock { folder, renewing }
}

/// Holds a lease while `work` says that there is some, and for a minute after,
/// until `work` ends (`KeepAwake.holdWhileWanted`).
pub async fn publish_work(
    temporary: PathBuf,
    clock: Arc<dyn Clock>,
    uuids: Arc<dyn UuidSource>,
    mut work: watch::Receiver<bool>,
) {
    let mut lease = None;
    loop {
        let wanted = *work.borrow_and_update();
        // Until the next word, or until time has something to do.
        let due = match (wanted, lease.is_some()) {
            (true, false) => {
                let name = format!("{LEASE}{}.lock", uuids.v4());
                let folder = locks(&temporary).join(name);
                match take(&folder, time_of(clock.as_ref())) {
                    Ok(true) => {
                        lease = Some(held(folder, &clock));
                        None
                    }
                    taken => {
                        tracing::warn!(?taken, "could not hold a lease for this server's work");
                        Some(clock.sleep(LEASE_RETRY))
                    }
                }
            }
            (false, true) => Some(clock.sleep(GRACE)),
            _ => None,
        };
        let releases = due.is_some() && !wanted;
        tokio::select! {
            changed = work.wait_for(|now| *now != wanted) => {
                if changed.is_err() {
                    break;
                }
            }
            () = async { match due { Some(due) => due.await, None => std::future::pending().await } } => {
                if releases {
                    lease = None;
                }
            }
        }
    }
}

/// Whether any server on this machine, this one included, holds a live lease.
/// What cannot be read counts as work.
pub fn machine_has_work(temporary: &Path, clock: &dyn Clock) -> bool {
    let folder = locks(temporary);
    let entries = match std::fs::read_dir(&folder) {
        Ok(entries) => entries,
        Err(error) => return error.kind() != io::ErrorKind::NotFound,
    };
    let now = time_of(clock);
    let live = |name: &str| {
        let name = name.strip_suffix(".lock").unwrap_or(name);
        match std::fs::metadata(folder.join(format!("{name}.lock"))) {
            Ok(found) => found.modified().map_or(true, |at| {
                now.duration_since(at).map_or(true, |age| age <= STALE)
            }),
            Err(error) => error.kind() != io::ErrorKind::NotFound,
        }
    };
    entries.into_iter().any(|entry| {
        entry.map_or(true, |entry| {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            name.starts_with(LEASE) && live(&name)
        })
    })
}
