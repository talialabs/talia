//! Where a tracked clone is made, and **the only code of the clones that
//! deletes**.
//!
//! Git does not clone into the destination itself. It clones into
//! `<destination>/.talia-clone-<32 hex>/repo`, and what it made moves up when
//! it is whole. So a clone that fails or is cancelled takes back that folder
//! and nothing else, whatever came to be beside it meanwhile. Upstream clones
//! into the destination and then removes all of it if it holds a `.git`
//! (`discardClone`), which also takes what a person put there.
//!
//! The folder holds a `lock` file that is locked for as long as its clone runs.
//! One that a server left behind (it was killed) is taken back by the next
//! clone into the same destination, when it can lock that file.

use std::ffi::OsStr;
use std::fs::{File, TryLockError};
use std::io;
use std::path::{Path, PathBuf};

use rustix::fs::{CWD, RenameFlags, renameat_with};
use rustix::io::Errno;

const PREFIX: &str = ".talia-clone-";
const LOCK: &str = "lock";
const REPOSITORY: &str = "repo";

const NOT_EMPTY: &str = "Destination path already exists and is not empty.";

/// A folder this module made, locked while the value lives.
#[derive(Debug)]
pub(super) struct Staging {
    folder: PathBuf,
    _lock: File,
}

impl Staging {
    /// Where git is to clone to. It does not exist yet.
    pub(super) fn repository(&self) -> PathBuf {
        self.folder.join(REPOSITORY)
    }

    /// A new folder inside `destination`. `id` tells it from any other.
    pub(super) fn new(destination: &Path, id: &str) -> io::Result<Self> {
        let id: String = id.chars().filter(char::is_ascii_hexdigit).collect();
        let folder = destination.join(format!("{PREFIX}{id:0>32}"));
        std::fs::create_dir_all(destination)?;
        std::fs::create_dir(&folder)?;
        let lock = File::create_new(folder.join(LOCK))?;
        lock.try_lock().map_err(io::Error::other)?;
        Ok(Self {
            folder,
            _lock: lock,
        })
    }

    /// Moves what git made into `destination`, which must hold nothing but this
    /// folder. The error is what the user is told.
    pub(super) fn move_up(&self, destination: &Path) -> Result<(), String> {
        let unread = |_| "The repository could not be cloned.".to_owned();
        for entry in std::fs::read_dir(destination).map_err(unread)? {
            if entry.map_err(unread)?.path() != self.folder {
                return Err(NOT_EMPTY.to_owned());
            }
        }
        let repository = self.repository();
        let mut names = std::fs::read_dir(&repository)
            .map_err(unread)?
            .map(|entry| entry.map(|entry| entry.file_name()))
            .collect::<io::Result<Vec<_>>>()
            .map_err(unread)?;
        // Git's own folder first: with it in place a stop halfway loses nothing.
        names.sort_by_key(|name| name != OsStr::new(".git"));
        for name in names {
            let moved = move_if_free(&repository.join(&name), &destination.join(&name));
            moved.map_err(|error| match error.kind() {
                io::ErrorKind::AlreadyExists => NOT_EMPTY.to_owned(),
                _ => unread(error),
            })?;
        }
        Ok(())
    }

    /// Takes the folder back, with all git put into it.
    pub(super) fn remove(self) {
        if let Err(error) = remove_staging(&self.folder) {
            tracing::warn!(%error, folder = %self.folder.display(), "could not remove a clone's folder");
        }
    }
}

/// Renames `from` to `to` unless something is there: what a person put there
/// after the destination was looked at is not overwritten.
fn move_if_free(from: &Path, to: &Path) -> io::Result<()> {
    match renameat_with(CWD, from, CWD, to, RenameFlags::NOREPLACE) {
        // A file system that cannot promise it (some network ones): look, then move.
        Err(Errno::INVAL | Errno::NOSYS | Errno::NOTSUP) => match to.symlink_metadata() {
            Ok(_) => Err(io::ErrorKind::AlreadyExists.into()),
            Err(_) => std::fs::rename(from, to),
        },
        other => Ok(other?),
    }
}

/// Whether `name` is one [`Staging::new`] gives.
fn is_staging_name(name: &OsStr) -> bool {
    name.to_str()
        .and_then(|name| name.strip_prefix(PREFIX))
        .is_some_and(|id| id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// **The one function that deletes.** It removes `folder` if it is a real
/// directory (no link) with a name of ours that holds nothing but the lock file
/// and the folder git cloned to.
fn remove_staging(folder: &Path) -> io::Result<()> {
    let refused = |why: &str| Err(io::Error::other(why.to_owned()));
    if !folder.file_name().is_some_and(is_staging_name) {
        return refused("not a folder of a clone");
    }
    match std::fs::symlink_metadata(folder) {
        Ok(meta) if meta.is_dir() => {}
        Ok(_) => return refused("not a directory"),
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    }
    for entry in std::fs::read_dir(folder)? {
        let name = entry?.file_name();
        if name != LOCK && name != REPOSITORY {
            return refused("something else was put into the folder of a clone");
        }
    }
    std::fs::remove_dir_all(folder)
}

/// Takes back what clones of an earlier run left in `destination`. Nothing is
/// touched if it holds anything else, or if a clone still runs there.
pub(super) fn remove_left_over(destination: &Path) {
    let Ok(entries) = std::fs::read_dir(destination) else {
        return;
    };
    let Ok(folders) = entries
        .map(|entry| entry.map(|entry| entry.path()))
        .collect::<io::Result<Vec<_>>>()
    else {
        return;
    };
    let ours = |folder: &PathBuf| folder.file_name().is_some_and(is_staging_name);
    if !folders.iter().all(ours) {
        return;
    }
    for folder in folders {
        let lock = match File::open(folder.join(LOCK)) {
            Ok(lock) => lock,
            Err(error) => {
                // A folder that stopped between being made and being locked
                // is empty, and `remove_dir` takes nothing else.
                if error.kind() == io::ErrorKind::NotFound {
                    let _ = std::fs::remove_dir(&folder);
                }
                continue;
            }
        };
        match lock.try_lock() {
            Ok(()) => {
                if let Err(error) = remove_staging(&folder) {
                    tracing::warn!(%error, folder = %folder.display(), "left a clone's folder");
                }
            }
            Err(TryLockError::WouldBlock) => {}
            Err(TryLockError::Error(error)) => {
                tracing::warn!(%error, folder = %folder.display(), "left a clone's folder");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    fn listed(folder: &Path) -> Vec<String> {
        let mut names: Vec<_> = fs::read_dir(folder)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    /// What git would have made.
    fn clone_into(staging: &Staging) {
        let repository = staging.repository();
        fs::create_dir_all(repository.join(".git")).unwrap();
        fs::write(repository.join("README"), "read me\n").unwrap();
    }

    #[test]
    fn a_whole_clone_moves_up_and_a_part_of_one_is_taken_back() {
        let dir = tempfile::tempdir().unwrap();
        let destination = dir.path().join("here");
        let staging = Staging::new(&destination, "0123-4567").unwrap();
        clone_into(&staging);
        staging.move_up(&destination).unwrap();
        staging.remove();
        assert_eq!(listed(&destination), [".git", "README"]);

        // A second destination: what a person put beside the clone stays.
        let destination = dir.path().join("there");
        let staging = Staging::new(&destination, "89ab").unwrap();
        clone_into(&staging);
        fs::write(destination.join("README"), "mine\n").unwrap();
        assert_eq!(staging.move_up(&destination), Err(NOT_EMPTY.to_owned()));
        staging.remove();
        assert_eq!(listed(&destination), ["README"]);
        assert_eq!(
            fs::read_to_string(destination.join("README")).unwrap(),
            "mine\n"
        );
    }

    #[test]
    fn nothing_is_overwritten_by_a_move() {
        let dir = tempfile::tempdir().unwrap();
        let [from, to] = ["from", "to"].map(|name| dir.path().join(name));
        fs::write(&from, "git's\n").unwrap();
        fs::write(&to, "mine\n").unwrap();
        let refused = move_if_free(&from, &to).unwrap_err();
        assert_eq!(refused.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read_to_string(&to).unwrap(), "mine\n");
        assert!(from.exists());
    }

    #[test]
    fn only_a_folder_of_a_clone_that_has_ended_is_removed() {
        let dir = tempfile::tempdir().unwrap();
        let destination = dir.path().join("here");
        let running = Staging::new(&destination, "1").unwrap();
        clone_into(&running);
        let name = running.folder.clone();
        remove_left_over(&destination);
        assert!(name.join(REPOSITORY).join("README").exists());

        // The server that made it is gone: the next clone takes it back.
        drop(running);
        remove_left_over(&destination);
        assert_eq!(listed(&destination), Vec::<String>::new());

        // Anything else in the destination, and nothing is touched.
        let left = Staging::new(&destination, "2").unwrap().folder;
        fs::write(destination.join("notes"), "x").unwrap();
        remove_left_over(&destination);
        assert!(left.is_dir());
        fs::remove_file(destination.join("notes")).unwrap();

        // Something else inside the folder keeps it, and so does another name
        // or a link.
        fs::write(left.join("notes"), "x").unwrap();
        remove_left_over(&destination);
        assert!(left.join("notes").exists());
        let other = dir.path().join("other");
        fs::create_dir(&other).unwrap();
        fs::write(other.join("kept"), "x").unwrap();
        assert!(remove_staging(&other).is_err());
        let link = dir.path().join(format!("{PREFIX}{:0>32}", "3"));
        std::os::unix::fs::symlink(&other, &link).unwrap();
        assert!(remove_staging(&link).is_err());
        assert!(other.join("kept").exists());
    }
}
