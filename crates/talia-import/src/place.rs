//! The last step: the new state folder goes where the old one is.

use std::fs;
use std::path::{Path, PathBuf};

use rustix::fs::{CWD, RenameFlags, renameat_with};
use rustix::io::Errno;
use talia_store::StateDir;

use crate::OWNER_FILES;
use crate::error::{Error, Result, file};

/// Exchanges two folders in one step.
type Swap = fn(&Path, &Path) -> Result<(), Errno>;

/// Moves `staging` to `state`. What is there now goes to `backup`. With no
/// `backup` it is a folder that was looked at and found without data: it is
/// removed, but for anything that came into it since, which goes to `spare`.
/// Says where the old folder is now.
pub(crate) fn put(
    staging: &Path,
    state: &Path,
    backup: Option<&Path>,
    spare: &Path,
) -> Result<Option<PathBuf>> {
    put_by(staging, state, backup, spare, |a, b| {
        renameat_with(CWD, a, CWD, b, RenameFlags::EXCHANGE)
    })
}

fn put_by(
    staging: &Path,
    state: &Path,
    backup: Option<&Path>,
    spare: &Path,
    swap: Swap,
) -> Result<Option<PathBuf>> {
    let put = |error| file("put in place", state)(error);
    if !StateDir::new(staging).database().is_file() {
        return Err(Error::NoDatabase(staging.to_owned()));
    }
    if backup.is_none() && state.symlink_metadata().is_err() {
        fs::rename(staging, state).map_err(put)?;
        return Ok(None);
    }
    // The two change places in one step: whenever the import is killed, there
    // is data in the place, and what a later import removes is not the old. The
    // name between the steps is not the backup's, which would call the new copy
    // the old data.
    let aside = backup.unwrap_or(spare);
    let mut between = aside.as_os_str().to_owned();
    between.push(".swapping");
    let between = PathBuf::from(between);
    fs::rename(staging, &between).map_err(put)?;
    let old = match swap(&between, state) {
        Ok(()) => between,
        Err(error) => {
            fs::rename(&between, staging).map_err(put)?;
            if !matches!(error, Errno::INVAL | Errno::NOSYS | Errno::NOTSUP) {
                return Err(put(error.into()));
            }
            // Not every file system can do that.
            fs::rename(state, aside).map_err(file("move away", state))?;
            fs::rename(staging, state).map_err(|error| {
                let _ = fs::rename(aside, state);
                put(error)
            })?;
            aside.to_owned()
        }
    };
    if backup.is_none() && clear(&old, true) {
        return Ok(None);
    }
    if old != aside {
        fs::rename(&old, aside).map_err(file("move away", &old))?;
    }
    Ok(Some(aside.to_owned()))
}

/// Removes the owner lock and empty folders from `folder`, and `folder` itself
/// if that was all. Nothing else is removed. Says whether nothing of anybody's
/// is left. The lock is at the `top` only: further down a file of that name is
/// somebody's.
fn clear(folder: &Path, top: bool) -> bool {
    let Ok(entries) = fs::read_dir(folder) else {
        return false;
    };
    let mut cleared = true;
    for entry in entries {
        let Ok(entry) = entry else {
            return false;
        };
        let (name, path) = (entry.file_name(), entry.path());
        let name = name.to_string_lossy();
        let is_folder = entry.file_type().is_ok_and(|kind| kind.is_dir());
        if top && name.starts_with(OWNER_FILES) {
            let _ = fs::remove_file(&path).or_else(|_| fs::remove_dir_all(&path));
        } else if is_folder {
            cleared &= clear(&path, false);
        } else {
            // What NFS and FUSE call a removed file that is still open.
            cleared &= top && (name.starts_with(".nfs") || name.starts_with(".fuse_hidden"));
        }
    }
    // Not empty only with such a file, or with something that came just now.
    cleared && (fs::remove_dir(folder).is_ok() || fs::read_dir(folder).is_ok())
}

/// The old data that an import with `--replace` moved away and then did not get
/// to follow with the new: where a file system cannot swap two folders, a kill
/// between the two renames leaves `state` with no database. The newest, if so.
#[must_use]
pub fn left_aside(state: &Path) -> Option<PathBuf> {
    let has_database = |folder: &Path| StateDir::new(folder).database().is_file();
    if has_database(state) {
        return None;
    }
    let start = format!("{}.backup-", state.file_name()?.to_str()?);
    let entries = fs::read_dir(state.parent()?).ok()?;
    let paths = entries.filter_map(|entry| Some(entry.ok()?.path()));
    let backups = paths.filter(|path| {
        let name = path.file_name().and_then(|name| name.to_str());
        name.is_some_and(|name| name.starts_with(&start)) && has_database(path)
    });
    backups.max()
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, Ordering};

    use super::*;

    #[test]
    fn a_folder_without_a_database_is_not_put_in_place() {
        let dir = tempfile::tempdir().unwrap();
        let [new, state] = ["new", "state"].map(|name| dir.path().join(name));
        fs::create_dir(&new).unwrap();
        let refused = put(&new, &state, None, &dir.path().join("spare"));
        assert!(matches!(refused, Err(Error::NoDatabase(_))), "{refused:?}");
        assert!(!state.exists());
    }

    /// Killed at any moment, the import leaves either the old data there or the
    /// new. Often enough that a gap between two steps would be seen.
    #[test]
    fn there_is_data_in_the_place_all_the_time() {
        let dir = tempfile::tempdir().unwrap();
        let [new, state, old] = ["new", "state", "old"].map(|name| dir.path().join(name));
        fs::create_dir(&new).unwrap();
        fs::write(StateDir::new(&new).database(), "").unwrap();
        fs::create_dir(&state).unwrap();
        fs::write(state.join("mine"), "").unwrap();
        // What was there is put in place too, further down.
        fs::write(StateDir::new(&state).database(), "").unwrap();
        let done = AtomicBool::new(false);
        let missing = std::thread::scope(|scope| {
            let watching = scope.spawn(|| {
                let mut missing = 0;
                while !done.load(Ordering::Relaxed) {
                    missing += usize::from(!state.exists());
                }
                missing
            });
            for _ in 0..5_000 {
                put(&new, &state, Some(&old), &old).unwrap();
                assert!(old.join("mine").exists() && !new.exists());
                fs::rename(&old, &new).unwrap();
                put(&new, &state, Some(&old), &old).unwrap();
                fs::rename(&old, &new).unwrap();
            }
            done.store(true, Ordering::Relaxed);
            watching.join().unwrap()
        });
        assert_eq!(missing, 0);
    }

    #[test]
    fn where_folders_cannot_change_places_the_old_one_is_moved_away_first() {
        for written in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let [new, state, spare] = ["new", "state", "spare"].map(|name| dir.path().join(name));
            fs::create_dir(&new).unwrap();
            fs::write(StateDir::new(&new).database(), "").unwrap();
            let owner = talia_store::OwnerLock::acquire(&StateDir::new(&state)).unwrap();
            if written {
                fs::create_dir(state.join("secrets")).unwrap();
                fs::write(state.join("secrets/token"), "made up").unwrap();
            }
            let refuse: Swap = |_, _| Err(Errno::INVAL);
            let kept = put_by(&new, &state, None, &spare, refuse).unwrap();
            drop(owner);
            assert!(StateDir::new(&state).database().is_file());
            assert_eq!(kept, written.then(|| spare.clone()));
            assert_eq!(spare.join("secrets/token").exists(), written);
            assert_eq!(spare.exists(), written);
        }
    }

    #[test]
    fn data_that_was_moved_away_and_not_followed_is_found() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("userdata");
        fs::create_dir(&state).unwrap();
        assert_eq!(left_aside(&state), None);
        let old = dir.path().join("userdata.backup-20261222T010203");
        fs::create_dir(&old).unwrap();
        fs::write(StateDir::new(&old).database(), "").unwrap();
        assert_eq!(left_aside(&state), Some(old));
        fs::write(StateDir::new(&state).database(), "").unwrap();
        assert_eq!(left_aside(&state), None);
    }
}
