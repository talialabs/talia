//! The lock that keeps two servers of one machine from replacing one
//! installation at once (`providerMaintenanceCommandCoordinator.ts`), made as
//! `proper-lockfile` makes one: a folder whose time its holder keeps new. T3
//! Code takes the same folder, so an update of either waits for the other.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use sha2::{Digest as _, Sha256};
use talia_prims::Clock;
use tokio::task::JoinHandle;

/// A folder not renewed for this long belongs to nobody.
const STALE: Duration = Duration::from_secs(60);
const RENEW: Duration = Duration::from_secs(10);
const RETRY: Duration = Duration::from_secs(1);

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

/// The lock folder of `lock_key` under the temporary folder.
pub(crate) fn folder(temporary: &Path, lock_key: &str) -> PathBuf {
    let digest = Sha256::digest(lock_key.as_bytes());
    let name: String = digest
        .iter()
        .take(16)
        .map(|byte| format!("{byte:02x}"))
        .collect();
    temporary
        .join("t3code-provider-updates")
        .join(format!("{name}.lock"))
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
    let (held, clock) = (folder.clone(), Arc::clone(clock));
    let renewing = tokio::spawn(async move {
        loop {
            clock.sleep(RENEW).await;
            if let Err(error) = renew(&held, time_of(clock.as_ref())) {
                tracing::warn!(%error, "a provider update's lock was not renewed");
            }
        }
    });
    Some(MachineLock { folder, renewing })
}
