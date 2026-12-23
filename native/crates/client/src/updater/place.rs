//! The folder an update is made in: beside the app, so that it is on the same file system, and the
//! user's alone.

use std::fs::{DirBuilder, File, OpenOptions, TryLockError};
use std::io;
use std::os::unix::fs::{DirBuilderExt as _, MetadataExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};

use super::Failure;

const LOCK: &str = "lock";
/// The archive, as it was sent.
const DOWNLOAD: &str = "download";
/// The version that was unpacked.
const NEXT: &str = "next";

pub(super) fn failed(error: &io::Error) -> Failure {
    Failure::Folder(error.to_string())
}

/// Whether nobody but this user can change what is in the folder that `about` describes.
fn is_private(about: &std::fs::Metadata) -> bool {
    about.is_dir()
        && about.uid() == rustix::process::geteuid().as_raw()
        && about.mode() & 0o077 == 0
}

/// The folder, for as long as this updater is the only one in it.
#[derive(Debug)]
pub struct Folder {
    path: PathBuf,
    /// Let go of when this is dropped.
    _lock: File,
}

impl Folder {
    /// Where the updates of `app` are made: `.talia-desktop.update` beside `talia-desktop`.
    #[must_use]
    pub fn of(app: &Path) -> Option<PathBuf> {
        let name = app.file_name()?.to_str()?;
        Some(app.with_file_name(format!(".{name}.update")))
    }

    /// Makes it if it is not there, and takes it.
    ///
    /// # Errors
    /// When another updater has it, or when it is not this user's alone.
    pub fn take(app: &Path) -> Result<Self, Failure> {
        let path = Self::of(app).ok_or_else(|| Failure::Folder("it has no name".to_owned()))?;
        match DirBuilder::new().mode(0o700).create(&path) {
            Err(error) if error.kind() != io::ErrorKind::AlreadyExists => {
                return Err(failed(&error));
            }
            _ => {}
        }
        let about = std::fs::symlink_metadata(&path).map_err(|error| failed(&error))?;
        if !is_private(&about) {
            let why = format!("{} is not this user's alone", path.display());
            return Err(Failure::Folder(why));
        }
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .mode(0o600)
            .open(path.join(LOCK))
            .map_err(|error| failed(&error))?;
        match lock.try_lock() {
            Ok(()) => Ok(Self { path, _lock: lock }),
            Err(TryLockError::WouldBlock) => Err(Failure::Busy),
            Err(TryLockError::Error(error)) => Err(failed(&error)),
        }
    }

    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Where the archive is.
    #[must_use]
    pub fn download(&self) -> PathBuf {
        self.path.join(DOWNLOAD)
    }

    /// Where the archive was unpacked.
    #[must_use]
    pub fn next(&self) -> PathBuf {
        self.path.join(NEXT)
    }

    /// Deletes what was fetched and unpacked.
    ///
    /// # Errors
    /// When something of it stays.
    pub fn clear(&self) -> io::Result<()> {
        remove(&self.download())?;
        remove(&self.next())
    }
}

/// Deletes a file or folder, or neither. What a link names is left alone.
pub(super) fn remove(path: &Path) -> io::Result<()> {
    let done = match std::fs::symlink_metadata(path) {
        Ok(about) if about.is_dir() => std::fs::remove_dir_all(path),
        Ok(_) => std::fs::remove_file(path),
        Err(error) => Err(error),
    };
    match done {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        done => done,
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::{PermissionsExt as _, symlink};

    use super::*;

    #[test]
    fn one_updater_at_a_time() {
        let home = tempfile::tempdir().unwrap();
        let app = home.path().join("talia-desktop");
        let first = Folder::take(&app).unwrap();
        assert_eq!(first.path(), home.path().join(".talia-desktop.update"));
        assert_eq!(Folder::take(&app).unwrap_err(), Failure::Busy);
        drop(first);
        assert!(Folder::take(&app).is_ok());
    }

    #[test]
    fn a_folder_that_others_can_write_in_or_that_is_a_link_is_not_used() {
        let home = tempfile::tempdir().unwrap();
        let app = home.path().join("talia-desktop");
        let folder = Folder::of(&app).unwrap();
        std::fs::create_dir(&folder).unwrap();
        std::fs::set_permissions(&folder, PermissionsExt::from_mode(0o777)).unwrap();
        assert!(matches!(Folder::take(&app), Err(Failure::Folder(_))));
        std::fs::remove_dir(&folder).unwrap();
        let elsewhere = tempfile::tempdir().unwrap();
        symlink(elsewhere.path(), &folder).unwrap();
        assert!(matches!(Folder::take(&app), Err(Failure::Folder(_))));
    }
}
