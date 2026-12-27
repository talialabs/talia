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
    lock: File,
}

impl Drop for Folder {
    /// Closing it is not enough: a program that another thread starts at this moment has a copy of
    /// it for as long as it takes to start, and the folder would seem busy to whoever comes next.
    fn drop(&mut self) {
        let _ = self.lock.unlock();
    }
}

/// Where the archive was unpacked, in the folder `path`.
pub(super) fn next(path: &Path) -> PathBuf {
    path.join(NEXT)
}

impl Folder {
    /// Where the updates of `app` are made: `.talia-desktop.update` beside `talia-desktop`.
    #[must_use]
    pub fn of(app: &Path) -> Option<PathBuf> {
        let name = app.file_name()?.to_str()?;
        Some(app.with_file_name(format!(".{name}.update")))
    }

    /// Where it is, for whoever only reads what is written down there. None when it is not there,
    /// or not this user's alone: then nothing in it is believed.
    pub(super) fn seen(app: &Path) -> Option<PathBuf> {
        let path = Self::of(app)?;
        let about = std::fs::symlink_metadata(&path).ok()?;
        is_private(&about).then_some(path)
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
            Ok(()) => Ok(Self { path, lock }),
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
        next(&self.path)
    }

    /// Where the updater of an earlier version of talia kept the version before.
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

/// Linux names a program by where it lies now. One that was started just before a swap finds itself
/// in the update's folder, where its version waits to be kept or to come back: its app is still the
/// one beside that folder. None for every other place.
pub(super) fn name_before_the_swap(app: &Path) -> Option<PathBuf> {
    let next = app.parent()?.parent()?;
    let folder = next.parent().filter(|_| next.ends_with(NEXT))?;
    let name = folder.file_name()?.to_str()?;
    let name = name.strip_prefix('.')?.strip_suffix(".update")?;
    Some(folder.with_file_name(name))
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
    may_replace_on(app, |folder| {
        use rustix::fs::{StatVfsMountFlags, statvfs};
        statvfs(folder).is_ok_and(|disk| disk.f_flag.contains(StatVfsMountFlags::RDONLY))
    })
}

fn may_replace_on(app: &Path, is_read_only: impl Fn(&Path) -> bool) -> Result<(), Failure> {
    use rustix::fs::Access;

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
    if is_read_only(folder) {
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

/// Whether the disk the app lies on has [`exchange`], tried on two files of our own in the update's
/// folder: else that would only come out after the download and the quit.
///
/// # Errors
/// When it has not, and nothing of the try is left then.
pub fn may_exchange(app: &Path) -> Result<(), Failure> {
    may_exchange_by(app, exchange)
}

fn may_exchange_by(
    app: &Path,
    exchange: impl Fn(&Path, &Path) -> io::Result<()>,
) -> Result<(), Failure> {
    let folder = match Folder::take(app) {
        // Somebody updates here, and has tried it.
        Err(Failure::Busy) => return Ok(()),
        taken => taken?,
    };
    let [one, other] = ["try-one", "try-other"].map(|name| folder.path.join(name));
    let tried = remove(&one)
        .and_then(|()| remove(&other))
        .and_then(|()| std::fs::write(&one, "one"))
        .and_then(|()| std::fs::write(&other, "other"))
        .and_then(|()| exchange(&one, &other))
        .and_then(|()| std::fs::read(&one));
    let (_, _) = (remove(&one), remove(&other));
    if tried.is_ok_and(|now| now == b"other") {
        return Ok(());
    }
    // Where no update can ever be, the folder is of no use. What else is in it stays.
    let _ = remove(&folder.path.join(LOCK));
    let _ = std::fs::remove_dir(&folder.path);
    Err(Failure::Place("its disk cannot swap two files in one step"))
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
    fn a_program_that_is_just_starting_does_not_keep_the_folder() {
        let home = tempfile::tempdir().unwrap();
        let app = home.path().join("talia-desktop");
        let first = Folder::take(&app).unwrap();
        // As a process has it between its start and the program it becomes.
        let _copy = first.lock.try_clone().unwrap();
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
    fn on_a_disk_that_cannot_be_written_to_nothing_is_replaced() {
        let home = tempfile::tempdir().unwrap();
        let app = home.path().join("talia-desktop");
        std::fs::write(&app, "").unwrap();
        assert_eq!(may_replace_on(&app, |_| false), Ok(()));
        let refused = may_replace_on(&app, |folder| folder == home.path());
        let Err(Failure::Place(why)) = refused else {
            panic!("{refused:?}");
        };
        assert!(why.contains("cannot be written to"), "{why}");
    }

    #[test]
    fn a_disk_that_cannot_swap_two_files_is_found_out_before_anything_is_fetched() {
        let home = tempfile::tempdir().unwrap();
        let app = home.path().join("talia-desktop");
        std::fs::write(&app, "").unwrap();
        let folder = Folder::of(&app).unwrap();
        let left = || {
            let left = std::fs::read_dir(&folder).unwrap();
            left.map(|entry| entry.unwrap().file_name())
                .collect::<Vec<_>>()
        };
        // What overlayfs, NFS and FUSE say, and one that says yes and does nothing.
        let says_no = |_: &Path, _: &Path| Err(io::ErrorKind::InvalidInput.into());
        for exchange in [says_no, |_: &Path, _: &Path| Ok(())] {
            let refused = may_exchange_by(&app, exchange);
            assert!(matches!(refused, Err(Failure::Place(_))), "{refused:?}");
            assert!(!folder.exists());
        }
        assert_eq!(may_exchange(&app), Ok(()));
        assert_eq!(left(), ["lock"]);
        // What is kept there is not touched.
        std::fs::create_dir(folder.join(BEFORE)).unwrap();
        assert!(may_exchange_by(&app, says_no).is_err());
        assert_eq!(left(), [BEFORE]);
    }

    #[test]
    fn a_folder_that_others_can_write_in_or_that_is_a_link_is_not_used() {
        let home = tempfile::tempdir().unwrap();
        let app = home.path().join("talia-desktop");
        let folder = Folder::of(&app).unwrap();
        std::fs::create_dir(&folder).unwrap();
        std::fs::set_permissions(&folder, PermissionsExt::from_mode(0o777)).unwrap();
        assert!(matches!(Folder::take(&app), Err(Failure::Folder(_))));
        assert_eq!(Folder::seen(&app), None);
        std::fs::remove_dir(&folder).unwrap();
        let elsewhere = tempfile::tempdir().unwrap();
        symlink(elsewhere.path(), &folder).unwrap();
        assert!(matches!(Folder::take(&app), Err(Failure::Folder(_))));
        assert_eq!(Folder::seen(&app), None);
    }
}
