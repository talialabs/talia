//! Saving stale stat data without holding `index.lock` while git re-hashes
//! files (`saveIndexRefresh`): a private copy is refreshed and swapped in.

use std::collections::HashMap;
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};

use crate::core::Exec;
use crate::driver::GitDriver;
use crate::process::Env;
use crate::worktrees::{Swapping, swapping};

const CAPACITY: usize = 2_048;

/// Numbers the copies of the whole process: features have drivers of their own,
/// and two can refresh one index at the same time.
static COPIES: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Stamp {
    device: u64,
    inode: u64,
    size: u64,
    modified: (i64, i64),
    changed: (i64, i64),
}

pub(super) fn stamp(path: &Path) -> io::Result<Stamp> {
    let meta = std::fs::metadata(path)?;
    Ok(Stamp {
        device: meta.dev(),
        inode: meta.ino(),
        size: meta.size(),
        modified: (meta.mtime(), meta.mtime_nsec()),
        changed: (meta.ctime(), meta.ctime_nsec()),
    })
}

/// The indexes refreshed, and when: while `.git/index` is unchanged another
/// refresh would do nothing.
#[derive(Debug, Default)]
pub(crate) struct Refreshed {
    entries: Mutex<HashMap<PathBuf, (Stamp, i64)>>,
}

impl Refreshed {
    fn record(&self, index: &Path, stamp: Stamp, at_second: i64) {
        let mut entries = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        if entries.len() >= CAPACITY {
            entries.clear();
        }
        entries.insert(index.to_owned(), (stamp, at_second));
    }

    fn current(&self, index: &Path, now_second: i64) -> bool {
        let entries = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        entries.get(index).is_some_and(|(recorded, at_second)| {
            // Waiting for the next second avoids ambiguity on file systems
            // without nanoseconds.
            now_second > *at_second && stamp(index).is_ok_and(|current| current == *recorded)
        })
    }

    pub fn forget(&self, index: &Path) {
        let mut entries = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        entries.remove(index);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Saved {
    Refreshed,
    /// Nothing was done: the last refresh still holds.
    Skipped,
}

pub(crate) fn lock_path(index: &Path) -> PathBuf {
    let mut path = index.as_os_str().to_owned();
    path.push(".lock");
    path.into()
}

/// A private copy of the index, removed however the refresh ends: a caller
/// that is aborted drops it half way. git's lock of the copy goes with it,
/// which a git that is killed leaves.
///
/// An aborted refresh has sent git SIGTERM by then, its run being dropped
/// first, but has not waited for it: git ends on it without making a file, and
/// only a system call it is in at that moment can still make either one again.
struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        // The lock first: git renames it over the copy.
        let _ = std::fs::remove_file(lock_path(&self.0));
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Copies `index` to a new file `path`, keeping its time: a newer one can make
/// git trust racily clean entries. Only a file made here is removed again.
fn copy_index(index: &Path, path: PathBuf) -> io::Result<Scratch> {
    let modified = std::fs::metadata(index)?.modified()?;
    let mut from = std::fs::File::open(index)?;
    let mut to = std::fs::File::create_new(&path)?;
    let copy = Scratch(path);
    io::copy(&mut from, &mut to)?;
    to.set_times(std::fs::FileTimes::new().set_modified(modified))?;
    Ok(copy)
}

/// Moves `copy` over `index` under git's own lock, unless the index moved on.
fn swap_in(
    copy: &Path,
    index: &Path,
    original: Stamp,
    _swapping: &Swapping,
) -> io::Result<Option<Stamp>> {
    let lock = lock_path(index);
    std::fs::File::create_new(&lock)?;
    let swapped = (|| {
        if stamp(index)? != original {
            return Ok(None);
        }
        std::fs::rename(copy, index)?;
        stamp(index).map(Some)
    })();
    let _ = std::fs::remove_file(&lock);
    swapped
}

impl GitDriver {
    pub(crate) async fn save_index_refresh(
        &self,
        cwd: &Path,
        index: &Path,
        env: &Env,
        may_reuse: bool,
    ) -> Saved {
        let state = &self.status.index;
        let second = || self.clock.now_millis().div_euclid(1000);
        if may_reuse && state.current(index, second()) {
            return Saved::Skipped;
        }
        let Ok(original) = stamp(index) else {
            return Saved::Refreshed;
        };
        let number = COPIES.fetch_add(1, Ordering::Relaxed) + 1;
        let mut path = index.as_os_str().to_owned();
        path.push(format!(".talia-refresh-{}-{number}", std::process::id()));
        let copy = match copy_index(index, path.into()) {
            Ok(copy) => copy,
            Err(error) => {
                tracing::debug!(%error, "could not copy the index to refresh it");
                return Saved::Refreshed;
            }
        };
        if let Err(error) = self.refresh_copy(cwd, env, index, &copy.0, original).await {
            tracing::debug!(%error, "failed to save the refreshed index");
        }
        Saved::Refreshed
    }

    async fn refresh_copy(
        &self,
        cwd: &Path,
        env: &Env,
        index: &Path,
        copy: &Path,
        original: Stamp,
    ) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let state = &self.status.index;
        let copied = stamp(copy)?;
        let exec = Exec::new(
            "GitVcsDriver.statusDetails.refreshIndex",
            cwd,
            [
                // fsmonitor stays off for index writes.
                "-c",
                "core.fsmonitor=false",
                "-c",
                "core.untrackedCache=keep",
                // The real index keeps its shared index until the swap.
                "-c",
                "splitIndex.sharedIndexExpire=never",
                "update-index",
                "-q",
                "--ignore-submodules",
                "--refresh",
            ],
        )
        .env(env)
        .var("GIT_INDEX_FILE", copy)
        .allow_failure();
        let ran = self.run_git(exec).await?;
        if ran.exit_code != 0 && ran.exit_code != 1 {
            return Ok(());
        }
        let refreshed = stamp(copy)?;
        let second = self.clock.now_millis().div_euclid(1000);
        if refreshed == copied {
            state.record(index, original, second);
            return Ok(());
        }
        // A size change can mean git dropped an extension.
        if refreshed.size != original.size {
            return Ok(());
        }
        if tokio::fs::read(copy).await? == tokio::fs::read(index).await? {
            state.record(index, original, second);
            return Ok(());
        }
        if let Some(swapped) = swap_in(copy, index, original, &swapping().await)? {
            state.record(index, swapped, second);
        }
        Ok(())
    }
}
