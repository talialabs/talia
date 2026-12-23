//! All that is removed, moved or made read-only, below the folder of the
//! managed runtime (the file system part of `AntigravityInstallation.ts`).
//! Everything blocks: call it from a blocking thread.

use std::fs;
use std::io;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use talia_antigravity::managed::{self, Runtimes, is_symlink};
use talia_prims::{Clock, UuidSource};
use tokio::task::JoinHandle;

/// A lock not touched for this long belongs to a server that is gone.
const STALE_MS: i64 = 30_000;
const TOUCH: Duration = Duration::from_secs(10);
const RETRIES: u32 = 60;

#[derive(Debug, thiserror::Error)]
pub enum LockFailed {
    #[error("Another Antigravity installation is already in progress. Try again.")]
    Held,
    #[error("Could not lock the managed Antigravity directory. Try again.")]
    Io(#[from] io::Error),
    #[error("Lost the lock on the managed Antigravity directory. Try again.")]
    Lost,
}

/// Keeps other servers that share the folder from changing it at the same time.
/// The lock is the folder `<managed>.lock`, beside it, so that the managed
/// folder itself can be removed under the lock.
#[derive(Debug)]
pub struct Lock {
    path: PathBuf,
    /// When this server last changed the folder. Another that takes a lock
    /// for stale makes a new one, which says another time.
    mark: Mark,
    touching: JoinHandle<()>,
}

type Mark = Arc<Mutex<Option<SystemTime>>>;

fn changed(path: &Path) -> Option<SystemTime> {
    path.metadata().and_then(|info| info.modified()).ok()
}

fn is_ours(path: &Path, mark: &Mark) -> bool {
    let mark = mark.lock().unwrap_or_else(PoisonError::into_inner);
    mark.is_some() && changed(path) == *mark
}

/// Sets the lock's time, if it is still ours.
fn touch(path: &Path, mark: &Mark, now: SystemTime) -> io::Result<()> {
    let mut mark = mark.lock().unwrap_or_else(PoisonError::into_inner);
    if changed(path) != *mark {
        return Err(io::Error::other("another server has taken the lock"));
    }
    fs::File::open(path)?.set_modified(now)?;
    *mark = changed(path);
    Ok(())
}

impl Lock {
    /// To be asked before each change to what the lock guards: a server that
    /// stood still for a while may have lost it.
    ///
    /// # Errors
    /// When another server has taken it.
    pub fn held(&self) -> Result<(), LockFailed> {
        is_ours(&self.path, &self.mark)
            .then_some(())
            .ok_or(LockFailed::Lost)
    }
}

impl Drop for Lock {
    fn drop(&mut self) {
        self.touching.abort();
        if !is_ours(&self.path, &self.mark) {
            return;
        }
        if let Err(error) = fs::remove_dir(&self.path) {
            tracing::warn!(%error, "could not free the lock on Antigravity's folder");
        }
    }
}

fn age_ms(path: &Path, now: i64) -> Option<i64> {
    let changed = path.metadata().ok()?.modified().ok()?;
    let changed = changed.duration_since(UNIX_EPOCH).ok()?;
    Some(now.saturating_sub(i64::try_from(changed.as_millis()).unwrap_or(i64::MAX)))
}

/// # Errors
/// When another server keeps the lock or the folder cannot be written.
pub async fn lock(managed: &Path, clock: Arc<dyn Clock>) -> Result<Lock, LockFailed> {
    let mut name = managed.as_os_str().to_owned();
    name.push(".lock");
    let path = PathBuf::from(name);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut wait = 25;
    for _ in 0..=RETRIES {
        match fs::create_dir(&path) {
            Ok(()) => {
                let mark = Arc::new(Mutex::new(changed(&path)));
                let (touched, kept, clock) = (path.clone(), Arc::clone(&mark), Arc::clone(&clock));
                let touching = tokio::spawn(async move {
                    loop {
                        clock.sleep(TOUCH).await;
                        let now = u64::try_from(clock.now_millis()).unwrap_or_default();
                        let now = UNIX_EPOCH + Duration::from_millis(now);
                        if let Err(error) = touch(&touched, &kept, now) {
                            tracing::warn!(%error, "could not keep the lock fresh");
                        }
                    }
                });
                return Ok(Lock {
                    path,
                    mark,
                    touching,
                });
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                if age_ms(&path, clock.now_millis()).is_some_and(|age| age > STALE_MS) {
                    let _ = fs::remove_dir(&path);
                    continue;
                }
                clock.sleep(Duration::from_millis(wait)).await;
                wait = (wait * 2).min(150);
            }
            Err(error) => return Err(error.into()),
        }
    }
    Err(LockFailed::Held)
}

fn mode(path: &Path, mode: u32) -> io::Result<()> {
    fs::set_permissions(path, fs::Permissions::from_mode(mode))
}

fn inside(target: &Path, root: &Path) -> bool {
    matches!(
        (target.canonicalize(), root.canonicalize()),
        (Ok(target), Ok(root)) if target.starts_with(&root)
    )
}

/// Makes a release read-only, so that the program's own updater cannot replace
/// it in place. Refuses when a link leads out of it.
///
/// # Errors
/// When there is a link where there should be none, or the modes cannot be set.
pub fn protect(managed: &Path, directory: &Path, program: &Path) -> io::Result<()> {
    let record = directory.join(managed::RECORD);
    if managed::has_linked_root(managed)
        || is_symlink(directory)
        || is_symlink(program)
        || is_symlink(&record)
        || !inside(directory, &managed.join(managed::VERSIONS))
        || !inside(program, directory)
        || !inside(&record, directory)
    {
        return Err(io::Error::other(
            "the managed runtime contains an unexpected symbolic link",
        ));
    }
    mode(program, 0o555)?;
    mode(&record, 0o400)?;
    mode(directory, 0o500)
}

/// The modes of the program and of its record before they are moved into place.
///
/// # Errors
/// When they cannot be set.
pub fn seal(program: &Path, record: &Path) -> io::Result<()> {
    mode(program, 0o555)?;
    mode(record, 0o400)
}

/// Makes the folders below `directory` writable again. Follows no link and
/// leaves nothing outside the managed folder alone.
pub fn unlock(managed: &Path, directory: &Path) {
    if managed::has_linked_root(managed) || is_symlink(directory) || !inside(directory, managed) {
        return;
    }
    if !directory.symlink_metadata().is_ok_and(|info| info.is_dir()) {
        return;
    }
    let _ = mode(directory, 0o700);
    let Ok(entries) = fs::read_dir(directory) else {
        return;
    };
    for entry in entries.flatten() {
        if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            unlock(managed, &entry.path());
        }
    }
}

/// Removes a folder with all in it. It is first moved aside, so that another
/// owner of the lock can use its path at once; a link is removed, not what it
/// leads to.
///
/// # Errors
/// When it cannot be moved or removed; then it is moved back.
pub fn remove(directory: &Path, uuids: &dyn UuidSource) -> io::Result<()> {
    let Some(parent) = directory.parent() else {
        return Err(io::Error::other("there is nothing above this folder"));
    };
    // It says whose it was, should a crash leave it.
    let name = directory.file_name().and_then(|name| name.to_str());
    let name = name.unwrap_or_default();
    let aside = parent.join(format!(".remove-{name}-{}", uuids.v4()));
    match fs::rename(directory, &aside) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    }
    let removed = if is_symlink(&aside) {
        fs::remove_file(&aside)
    } else {
        fs::remove_dir_all(&aside)
    };
    if removed.is_err() && !directory.exists() {
        let _ = fs::rename(&aside, directory);
    }
    removed
}

/// A release folder: unlocked, then removed.
///
/// # Errors
/// As [`remove`].
pub fn remove_release(managed: &Path, directory: &Path, uuids: &dyn UuidSource) -> io::Result<()> {
    unlock(managed, directory);
    remove(directory, uuids)
}

/// Every release but the one in use and those that run. Which is in use is
/// read here: what was activated a moment ago may not be it any more.
pub fn prune(lock: &Lock, managed: &Path, runtimes: &Runtimes, uuids: &dyn UuidSource) {
    let versions = managed.join(managed::VERSIONS);
    let Ok(Some(active)) = managed::active(managed) else {
        return;
    };
    let Ok(entries) = fs::read_dir(&versions) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        let directory = versions.join(name);
        // None is chosen between the question and the removal.
        let _gate = runtimes.gate();
        if name == active.id || !managed::is_release_id(name) || runtimes.is_leased(&directory) {
            continue;
        }
        if lock.held().is_err() {
            return;
        }
        if let Err(error) = remove_release(managed, &directory, uuids) {
            tracing::warn!(%error, "could not remove an old Antigravity release");
        }
    }
}

/// Every entry of `managed` whose name `is_old` says is one of a release that
/// is no longer wanted. A link is removed, not what it leads to; a `managed`
/// that is itself a link is left alone.
pub fn remove_entries(
    managed: &Path,
    is_old: impl Fn(&str, &Path) -> bool,
    uuids: &dyn UuidSource,
) {
    if is_symlink(managed) {
        return;
    }
    let Ok(entries) = fs::read_dir(managed) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        let path = managed.join(name);
        if is_old(name, &path)
            && let Err(error) = remove(&path, uuids)
        {
            tracing::warn!(%error, "could not remove an old release");
        }
    }
}

/// Whether `path` itself was last changed more than `age` before `now_ms`.
#[must_use]
pub fn is_older(path: &Path, now_ms: i64, age: Duration) -> bool {
    let changed = path.symlink_metadata().and_then(|info| info.modified());
    let changed = changed
        .ok()
        .and_then(|it| it.duration_since(UNIX_EPOCH).ok());
    changed.is_some_and(|changed| {
        let changed = i64::try_from(changed.as_millis()).unwrap_or(i64::MAX);
        now_ms.saturating_sub(changed) >= i64::try_from(age.as_millis()).unwrap_or(i64::MAX)
    })
}

/// A folder of the installer's own, removed when this is dropped.
#[derive(Debug)]
pub struct Scratch {
    managed: PathBuf,
    pub path: PathBuf,
}

impl Scratch {
    /// The new folder `<parent>/<prefix><id>`.
    ///
    /// # Errors
    /// When it cannot be made.
    pub fn new(
        managed: &Path,
        parent: &Path,
        prefix: &str,
        uuids: &dyn UuidSource,
    ) -> io::Result<Self> {
        let path = parent.join(format!("{prefix}{}", uuids.v4()));
        fs::create_dir(&path)?;
        mode(&path, 0o700)?;
        Ok(Self {
            managed: managed.to_owned(),
            path,
        })
    }

    /// A folder outside the managed one, for trying a program out.
    ///
    /// # Errors
    /// When it cannot be made.
    pub fn temporary(uuids: &dyn UuidSource) -> io::Result<Self> {
        let parent = std::env::temp_dir();
        Self::new(&parent, &parent, "t3-antigravity-validate-", uuids)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        unlock(&self.managed, &self.path);
        let mut tries = 0;
        let removed = loop {
            tries += 1;
            match fs::remove_dir_all(&self.path) {
                // A cancelled download may have been opening its file on
                // another thread, which can put it here after the folder was
                // read. It does so once, so the next look finds it.
                Err(error) if error.kind() == io::ErrorKind::DirectoryNotEmpty && tries < 10 => {}
                removed => break removed,
            }
        };
        match removed {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => tracing::warn!(%error, "could not remove the installer's folder"),
        }
    }
}

/// Removes the downloaded archive once it is unpacked.
///
/// # Errors
/// When it cannot be removed.
pub fn remove_file(file: &Path) -> io::Result<()> {
    fs::remove_file(file)
}

#[cfg(test)]
mod tests {
    use talia_prims::{ManualClock, SystemRandom, Uuids};

    use super::*;

    /// A cancelled download's file may still be made while its folder goes.
    #[test]
    fn a_file_that_comes_late_does_not_keep_the_folder() {
        let temporary = tempfile::tempdir().unwrap();
        let managed = temporary.path().join("managed");
        fs::create_dir(&managed).unwrap();
        let uuids = Uuids::new(Arc::new(SystemRandom), Arc::new(ManualClock::default()));
        for round in 0..200 {
            let scratch = Scratch::new(&managed, &managed, ".install-", &uuids).unwrap();
            let folder = scratch.path.clone();
            // So many that they are still being removed when the file comes.
            for file in 0..50 {
                fs::write(folder.join(file.to_string()), "").unwrap();
            }
            let start = Arc::new(std::sync::Barrier::new(2));
            let late = {
                let (folder, start) = (folder.clone(), Arc::clone(&start));
                std::thread::spawn(move || {
                    start.wait();
                    // A little later each round.
                    for _ in 0..round * 1000 {
                        std::hint::spin_loop();
                    }
                    let _ = fs::write(folder.join("download"), "");
                })
            };
            start.wait();
            drop(scratch);
            late.join().unwrap();
            assert!(!folder.exists(), "round {round}");
        }
    }

    #[tokio::test]
    async fn a_lock_that_another_server_took_is_not_used_or_freed() {
        let temporary = tempfile::tempdir().unwrap();
        let managed = temporary.path().join("managed");
        let path = temporary.path().join("managed.lock");
        let clock = Arc::new(ManualClock::default());
        let ours = lock(&managed, clock).await.unwrap();
        assert!(ours.held().is_ok());
        // Another finds it stale and makes its own.
        fs::remove_dir(&path).unwrap();
        fs::create_dir(&path).unwrap();
        let later = UNIX_EPOCH + Duration::from_secs(3600);
        fs::File::open(&path).unwrap().set_modified(later).unwrap();
        assert!(matches!(ours.held(), Err(LockFailed::Lost)));
        drop(ours);
        assert!(path.is_dir(), "the other server's lock stays");
    }
}
