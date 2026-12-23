//! The last step: the new state folder goes where the old one is.

use std::fs;
use std::path::{Path, PathBuf};

use rustix::fs::{CWD, RenameFlags, renameat_with};
use rustix::io::Errno;
use talia_store::StateDir;

use crate::error::{Error, Result, file};

/// Moves `staging` to `state`, and what is there now to `backup`.
pub(crate) fn put(staging: &Path, state: &Path, backup: Option<&Path>) -> Result<()> {
    let put = |error| file("put in place", state)(error);
    if !StateDir::new(staging).database().is_file() {
        return Err(Error::NoDatabase(staging.to_owned()));
    }
    let Some(backup) = backup else {
        return instead_of_unused(staging, state).map_err(put);
    };
    // The two change places in one step: whenever the import is killed, there
    // is data in the place, and what a later import removes is not the old. The
    // name between the steps is not the backup's, which would call the new copy
    // the old data.
    let mut between = backup.as_os_str().to_owned();
    between.push(".swapping");
    let between = Path::new(&between);
    fs::rename(staging, between).map_err(put)?;
    let Err(error) = renameat_with(CWD, between, CWD, state, RenameFlags::EXCHANGE) else {
        return fs::rename(between, backup).map_err(file("move away", between));
    };
    fs::rename(between, staging).map_err(put)?;
    if !matches!(error, Errno::INVAL | Errno::NOSYS | Errno::NOTSUP) {
        return Err(put(error.into()));
    }
    // Not every file system can do that.
    fs::rename(state, backup).map_err(file("move away", state))?;
    fs::rename(staging, state).map_err(|error| {
        let _ = fs::rename(backup, state);
        put(error)
    })
}

/// Moves `staging` to `state`, where there is nothing or a folder with no data:
/// that of the owner lock the import holds.
fn instead_of_unused(staging: &Path, state: &Path) -> std::io::Result<()> {
    if state.symlink_metadata().is_err() {
        return fs::rename(staging, state);
    }
    match renameat_with(CWD, staging, CWD, state, RenameFlags::EXCHANGE) {
        // A later import would remove it too.
        Ok(()) => {
            let _ = fs::remove_dir_all(staging);
            Ok(())
        }
        Err(Errno::INVAL | Errno::NOSYS | Errno::NOTSUP) => {
            fs::remove_dir_all(state)?;
            fs::rename(staging, state)
        }
        Err(error) => Err(error.into()),
    }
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
        let refused = put(&new, &state, None);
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
                put(&new, &state, Some(&old)).unwrap();
                assert!(old.join("mine").exists() && !new.exists());
                fs::rename(&old, &new).unwrap();
                put(&new, &state, Some(&old)).unwrap();
                fs::rename(&old, &new).unwrap();
            }
            done.store(true, Ordering::Relaxed);
            watching.join().unwrap()
        });
        assert_eq!(missing, 0);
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
