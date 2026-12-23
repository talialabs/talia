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
/// The version that ran before the one that is installed.
const BEFORE: &str = "before";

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

    /// Where the version before is kept.
    #[must_use]
    pub fn before(&self) -> PathBuf {
        self.path.join(BEFORE)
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

/// Folders of programs that look after what is in them. Most belong to root, which alone would do.
const LOOKED_AFTER: [&str; 8] = [
    "Cellar", "Caskroom", "nix", "snap", "flatpak", "mise", ".asdf", "aqua",
];

/// Whether the person who runs the app may replace it: it and the folder it is in are theirs, and
/// nobody else looks after it. Nothing here ever asks for more rights.
///
/// # Errors
/// With the reason why not.
pub fn may_replace(app: &Path) -> Result<(), Failure> {
    use rustix::fs::{Access, StatVfsMountFlags};

    let no = |why| Err(Failure::Place(why));
    let user = rustix::process::geteuid();
    if user.is_root() {
        return no("it runs as root");
    }
    let mut names = app.components().map(|part| part.as_os_str());
    if names.any(|name| name == "AppTranslocation") {
        return no("macOS runs it from a place of its own; move it to Applications first");
    }
    let mut names = app.components().map(|part| part.as_os_str());
    if names.any(|name| LOOKED_AFTER.iter().any(|one| name == *one)) {
        return no("a package manager installed it");
    }
    let Some(folder) = app.parent() else {
        return no("it is in no folder");
    };
    let abouts = (std::fs::symlink_metadata(app), std::fs::metadata(folder));
    let (Ok(app), Ok(about)) = abouts else {
        return no("it is not where it was started");
    };
    if app.is_symlink() {
        return no("it is a link");
    }
    if app.uid() != user.as_raw() {
        return no("it belongs to another user");
    }
    let mounted = rustix::fs::statvfs(folder);
    if mounted.is_ok_and(|mount| mount.f_flag.contains(StatVfsMountFlags::RDONLY)) {
        return no("its disk cannot be written to; move it to your apps first");
    }
    let (theirs, sticky) = (about.uid() != user.as_raw() && about.uid() != 0, 0o1000);
    if theirs || about.mode() & 0o002 != 0 && about.mode() & sticky == 0 {
        return no("others can change its folder");
    }
    if rustix::fs::access(folder, Access::WRITE_OK | Access::EXEC_OK).is_err() {
        return no("its folder is not yours to write in");
    }
    Ok(())
}

/// Puts each of two files or folders in the other's place, in one step: nobody ever finds one of
/// the names without something behind it.
pub(super) fn exchange(one: &Path, other: &Path) -> io::Result<()> {
    use rustix::fs::{CWD, RenameFlags, renameat_with};

    renameat_with(CWD, one, CWD, other, RenameFlags::EXCHANGE)?;
    for path in [one, other] {
        // The step is done; this only makes it outlive a power failure sooner.
        if let Some(folder) = path.parent().and_then(|folder| File::open(folder).ok()) {
            let _ = folder.sync_all();
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::{PermissionsExt, symlink};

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
    fn only_what_is_the_persons_own_is_replaced() {
        let home = tempfile::tempdir().unwrap();
        let folder = home.path().join("bin");
        let app = folder.join("talia-desktop");
        std::fs::create_dir(&folder).unwrap();
        std::fs::write(&app, "").unwrap();
        let rights = |mode| {
            std::fs::set_permissions(&folder, PermissionsExt::from_mode(mode)).unwrap();
            may_replace(&app)
        };
        assert_eq!(rights(0o755), Ok(()));
        assert_eq!(rights(0o775), Ok(()));
        assert!(rights(0o555).is_err());
        assert!(rights(0o777).is_err());
        assert_eq!(rights(0o1777), Ok(()));
        // Another user's.
        assert!(may_replace(Path::new("/usr/bin/env")).is_err());
        assert!(may_replace(Path::new("/bin/sh")).is_err());
        assert!(may_replace(&folder.join("gone")).is_err());
        let link = folder.join("link");
        symlink(&app, &link).unwrap();
        assert!(may_replace(&link).is_err());
        for name in ["AppTranslocation", "Caskroom", "Cellar", "nix"] {
            let folder = home.path().join(name).join("x");
            std::fs::create_dir_all(&folder).unwrap();
            std::fs::write(folder.join("talia"), "").unwrap();
            let refused = may_replace(&folder.join("talia"));
            assert!(matches!(refused, Err(Failure::Place(_))), "{name}");
        }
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
