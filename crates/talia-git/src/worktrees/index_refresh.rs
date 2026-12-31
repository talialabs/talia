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

/// Held while talia has git's lock of an index for the moment of a swap. One for the whole process:
/// features have drivers of their own, and one makes the worktree whose status another reads.
static SWAP: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Taken by whoever swaps a refreshed copy in, before it makes the lock.
pub(crate) type Swapping = tokio::sync::MutexGuard<'static, ()>;

pub(crate) async fn swapping() -> Swapping {
    SWAP.lock().await
}

/// Whether git holds this lock of an index. That of a swap here is waited for: it is over at once,
/// and nobody would ask again then.
pub(crate) async fn is_locked(lock: &Path) -> io::Result<bool> {
    if !tokio::fs::try_exists(lock).await? {
        return Ok(false);
    }
    #[cfg(test)]
    tests::WAITS.notify_one();
    drop(swapping().await);
    fs::exists(lock)
}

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

/// Removed when the refresh is over, however it ends, with git's lock of it,
/// which a git that is killed leaves.
struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        // The lock first: git renames it over the copy.
        let _ = fs::remove_file(beside(&self.0, ".lock"));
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
        // Not the creator's cancel: a move's call ends once the thread is moved,
        // and every later status would read every file.
        let driver = self.with_cancel(self.lifetime.clone());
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
        self.swap_refreshed_with(worktree, index, checkout, std::future::ready(()))
            .await
    }

    /// `locked` runs while the lock is there. Only a test stops at it: given up there, the lock would
    /// stay.
    async fn swap_refreshed_with(
        &self,
        worktree: &Path,
        index: &Path,
        checkout: Duration,
        locked: impl Future<Output = ()>,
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
        let _swapping = swapping().await;
        fs::hard_link(&copy.0, &lock)?;
        locked.await;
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

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use talia_prims::UuidSource;
    use tokio::sync::{Notify, oneshot};

    use super::*;
    use crate::status::LocalStatusOptions;
    use crate::{Env, GitSettings, wait_for_abandoned};

    /// Somebody has seen a lock and waits for a swap.
    pub(super) static WAITS: Notify = Notify::const_new();

    #[derive(Debug)]
    struct Ids;

    impl UuidSource for Ids {
        fn v4(&self) -> String {
            "id".to_owned()
        }

        fn v7(&self) -> String {
            self.v4()
        }
    }

    /// Runs a script in `root`, and gives the environment for drivers there.
    fn repository(root: &Path, script: &str) -> Env {
        let mut env = Env::new();
        for (key, value) in [
            ("PATH", "/usr/bin:/bin:/usr/local/bin"),
            ("GIT_CONFIG_NOSYSTEM", "1"),
        ] {
            env.insert(key.into(), value.into());
        }
        env.insert("HOME".into(), root.into());
        let status = std::process::Command::new("sh")
            .args(["-c", script])
            .current_dir(root)
            .env_clear()
            .envs(&env)
            .status()
            .expect("sh runs");
        assert!(status.success());
        env
    }

    /// One feature's driver made the worktree, another's reads its status just as the index is
    /// swapped.
    #[tokio::test]
    async fn a_status_waits_for_the_swap_of_another_driver_and_not_for_git() {
        let temp = tempfile::tempdir().expect("a folder");
        let root = temp.path();
        let env = repository(
            root,
            "set -e
             git -c init.defaultBranch=main init -q
             echo one > a.txt && git add a.txt",
        );
        let maker = GitDriver::new(GitSettings::new(env.clone()), Arc::new(Ids));
        let reader = GitDriver::new(GitSettings::new(env), Arc::new(Ids));
        let index = root.join(".git/index");
        let lock = beside(&index, ".lock");

        let (linked, is_linked) = oneshot::channel();
        let (release, released) = oneshot::channel::<()>();
        let locked = async move {
            let _ = linked.send(());
            let _ = released.await;
        };
        let checkout = Duration::from_secs(1);
        let mut swap = Box::pin(maker.swap_refreshed_with(root, &index, checkout, locked));
        tokio::select! {
            done = &mut swap => panic!("the swap ended: {done:?}"),
            _ = is_linked => {}
        }
        assert!(lock.exists());
        let options = LocalStatusOptions::default();
        let mut status = Box::pin(reader.status_details_local(root, options));
        tokio::select! {
            biased;
            told = &mut status => panic!("it did not wait, and was told: {:?}", told.err()),
            () = WAITS.notified() => {}
        }
        release.send(()).expect("the swap waits");
        let (swapped, told) = tokio::join!(swap, status);
        swapped.expect("the swap");
        assert!(told.expect("a status").is_repo);

        fs::write(&lock, "").expect("git's lock");
        let options = LocalStatusOptions::default();
        let told = reader.status_details_local(root, options).await;
        let why = told.err().expect("git holds it").to_string();
        assert!(why.contains("Git index is locked"), "{why}");
    }

    fn copies(git_dir: &Path) -> Vec<String> {
        fs::read_dir(git_dir)
            .expect("the git folder")
            .map(|entry| entry.expect("an entry").file_name())
            .map(|name| name.to_string_lossy().into_owned())
            .filter(|name| name.contains(".talia-refresh"))
            .collect()
    }

    /// The real git holds its lock of the copy while a filter reads a file.
    /// The filter stops it first: it cannot remove the lock itself.
    #[tokio::test]
    async fn a_swap_given_up_leaves_no_copy_and_no_lock() {
        let temp = tempfile::tempdir().expect("a folder");
        let root = temp.path();
        let env = repository(
            root,
            "set -e
             mkfifo pipe
             git -c init.defaultBranch=main init -q
             echo one > a.txt && git add a.txt
             git config filter.slow.clean \"kill -STOP \\$PPID; : > '$PWD/pipe'; exec sleep 30\"
             echo '*.txt filter=slow' > .git/info/attributes
             touch -d 2001-01-01T00:00:00Z a.txt",
        );
        let (running, runs) = tokio::sync::oneshot::channel();
        let pipe = root.join("pipe");
        std::thread::spawn(move || running.send(fs::read(pipe).is_ok()));

        let driver = GitDriver::new(GitSettings::new(env), Arc::new(Ids));
        let index = root.join(".git/index");
        let mut swap = Box::pin(driver.swap_refreshed(root, &index, Duration::from_secs(1)));
        tokio::select! {
            done = &mut swap => panic!("the swap ended: {done:?}"),
            _ = runs => {}
        }
        let held = copies(&root.join(".git"));
        assert!(held.iter().any(|name| name.ends_with(".lock")), "{held:?}");
        drop(swap);

        assert_eq!(copies(&root.join(".git")), Vec::<String>::new());
        assert!(wait_for_abandoned(Duration::from_secs(20)));
    }
}
