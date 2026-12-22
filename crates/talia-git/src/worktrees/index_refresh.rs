//! A checkout stamps files in the second it writes the index, and git then
//! re-reads each of them on every status. Refreshing once in a later second
//! stops that (`refreshNewWorktreeIndex` of `GitVcsDriverCore.ts`).

use std::collections::HashMap;
use std::fs;
use std::io;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, UNIX_EPOCH};

use tokio::task::JoinHandle;

use crate::core::Exec;
use crate::driver::{GitDriver, resolve_path};
use crate::error::Result;
use talia_prims::js::trim as js_trim;

/// A refresh re-reads every checked-out file.
const TIMEOUT: Duration = Duration::from_secs(5 * 60);

/// The refreshes still to come, by worktree. A removal stops the one of its
/// folder, which writes beside the index.
#[derive(Default)]
pub(crate) struct IndexRefreshes(Mutex<HashMap<PathBuf, JoinHandle<()>>>);

impl IndexRefreshes {
    fn tasks(&self) -> std::sync::MutexGuard<'_, HashMap<PathBuf, JoinHandle<()>>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn take(&self, worktree: &Path) -> Option<JoinHandle<()>> {
        self.tasks().remove(worktree)
    }

    pub(crate) async fn stop(&self, worktree: &Path) {
        if let Some(task) = self.take(worktree) {
            task.abort();
            let _ = task.await;
        }
    }
}

/// Removed when the refresh is over, however it ends.
struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn modified(index: &Path) -> Option<Duration> {
    let modified = fs::metadata(index).ok()?.modified().ok()?;
    modified.duration_since(UNIX_EPOCH).ok()
}

fn stamp(index: &Path) -> io::Result<(u64, u64, i64, i64)> {
    let info = fs::metadata(index)?;
    Ok((info.size(), info.ino(), info.mtime(), info.mtime_nsec()))
}

fn beside(index: &Path, ending: &str) -> PathBuf {
    let mut name = index.as_os_str().to_owned();
    name.push(ending);
    name.into()
}

impl GitDriver {
    async fn refresh_index(&self, worktree: &Path, index: Option<&Path>) -> Result<()> {
        let mut exec = Exec::new(
            "GitVcsDriver.createWorktree.refreshIndex",
            worktree,
            ["update-index", "-q", "--refresh", "--force-write-index"],
        )
        .timeout(TIMEOUT);
        if let Some(index) = index {
            exec = exec.var("GIT_INDEX_FILE", index);
        }
        self.run_git(exec).await.map(|_| ())
    }

    /// With `wait`, the index is done when this returns. Without, the last
    /// step happens in the background.
    pub(crate) async fn refresh_new_index(&self, worktree: &Path, wait: bool) -> Result<()> {
        let exec = Exec::new(
            "GitVcsDriver.createWorktree.indexPath",
            worktree,
            ["rev-parse", "--git-path", "index"],
        );
        let index = resolve_path(worktree, js_trim(&self.stdout(exec).await?));
        let checkout = modified(&index);
        self.refresh_index(worktree, None).await?;
        let (Some(checkout), Some(refreshed)) = (checkout, modified(&index)) else {
            return Ok(());
        };
        if refreshed.as_secs() > checkout.as_secs() {
            return Ok(());
        }
        // The new index's own stamp stands for "now": file times come from the
        // filesystem's clock, which need not be this machine's.
        let checkout = Duration::from_secs(checkout.as_secs());
        let delay = (checkout + Duration::from_millis(1050)).saturating_sub(refreshed);
        if delay >= Duration::from_secs(2) {
            return Ok(());
        }
        if wait || delay.is_zero() {
            tokio::time::sleep(delay).await;
            return self.refresh_index(worktree, None).await;
        }
        // Waiting here would hold up the thread's agent, and refreshing in
        // place later would hold the index lock while its setup script and
        // agent run git. So a copy is refreshed and swapped in.
        let driver = self.clone();
        let folder = worktree.to_owned();
        let task = tokio::spawn(async move {
            let later = async {
                tokio::time::sleep(delay).await;
                driver.swap_refreshed(&folder, &index, checkout).await
            };
            tokio::select! {
                () = driver.lifetime.cancelled() => {}
                done = later => if let Err(error) = done {
                    tracing::debug!(%error, "the new worktree's index was not refreshed");
                },
            }
        });
        let replaced = {
            let mut tasks = self.index_refreshes.tasks();
            tasks.retain(|_, task| !task.is_finished());
            tasks.insert(worktree.to_owned(), task)
        };
        if let Some(replaced) = replaced {
            replaced.abort();
        }
        Ok(())
    }

    /// Takes git's lock only to swap the copy in, and not if git holds it or
    /// the index changed since the copy.
    async fn swap_refreshed(
        &self,
        worktree: &Path,
        index: &Path,
        checkout: Duration,
    ) -> io::Result<()> {
        let copy = Scratch(beside(index, ".talia-refresh"));
        let copied = stamp(index)?;
        fs::copy(index, &copy.0)?;
        // The checkout's time, so this refresh still re-reads its files.
        fs::File::options()
            .write(true)
            .open(&copy.0)?
            .set_modified(UNIX_EPOCH + checkout)?;
        self.refresh_index(worktree, Some(&copy.0))
            .await
            .map_err(io::Error::other)?;
        let lock = beside(index, ".lock");
        fs::hard_link(&copy.0, &lock)?;
        let swapped = match stamp(index) {
            Ok(now) if now == copied => fs::rename(&lock, index),
            Ok(_) => fs::remove_file(&lock),
            Err(error) => Err(error),
        };
        if swapped.is_err() {
            let _ = fs::remove_file(&lock);
        }
        swapped
    }

    /// Waits for the refresh of a new worktree's index, if one is under way.
    pub async fn index_refreshed(&self, worktree: &Path) {
        let task = self.index_refreshes.take(worktree);
        if let Some(task) = task {
            let _ = task.await;
        }
    }
}
