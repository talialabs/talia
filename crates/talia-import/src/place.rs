//! The last step: the new state folder goes where the old one is.

use std::fs;
use std::path::Path;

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
        return fs::rename(staging, state).map_err(put);
    };
    // The two change places in one step: whenever the import is killed, there
    // is data in the place, and what a later import removes is not the old.
    fs::rename(staging, backup).map_err(put)?;
    let Err(error) = renameat_with(CWD, backup, CWD, state, RenameFlags::EXCHANGE) else {
        return Ok(());
    };
    fs::rename(backup, staging).map_err(put)?;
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
}
