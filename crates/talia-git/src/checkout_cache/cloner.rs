//! Copy-on-write clones, which upstream makes with `clonefile(2)`
//! (`vcs/CheckoutCloner.ts`). The cache is given its cloner, so everything
//! else about it is tested where there is no such call.

use std::io;
use std::path::Path;
use std::sync::Arc;

/// Copies a file, a link or a whole folder in one call, sharing data blocks
/// until either copy changes.
pub trait CheckoutCloner: Send + Sync + std::fmt::Debug {
    /// `destination` must not exist. Blocks, a large folder for hundreds of
    /// milliseconds.
    fn clone_path(&self, source: &Path, destination: &Path) -> io::Result<()>;
}

/// The platform's own, where it can clone a folder: macOS.
#[must_use]
pub fn native_cloner() -> Option<Arc<dyn CheckoutCloner>> {
    #[cfg(target_os = "macos")]
    {
        Some(Arc::new(Clonefile))
    }
    #[cfg(not(target_os = "macos"))]
    {
        None
    }
}

/// `fclonefileat(2)` of an open file, link or folder.
#[cfg(target_os = "macos")]
#[derive(Debug)]
struct Clonefile;

#[cfg(target_os = "macos")]
impl CheckoutCloner for Clonefile {
    fn clone_path(&self, source: &Path, destination: &Path) -> io::Result<()> {
        use rustix::fs::{CWD, CloneFlags, Mode, OFlags, fclonefileat, open};

        // `SYMLINK` opens a link itself instead of what it points to.
        let flags = OFlags::RDONLY | OFlags::SYMLINK | OFlags::NONBLOCK | OFlags::CLOEXEC;
        let source = open(source, flags, Mode::empty())?;
        fclonefileat(source, CWD, destination, CloneFlags::NOFOLLOW)?;
        Ok(())
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use std::fs;
    use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
    use std::path::Path;

    use super::*;

    fn backdate(path: &Path) {
        use rustix::fs::{AtFlags, CWD, Timespec, Timestamps, utimensat};
        let time = Timespec {
            tv_sec: 1_000_000,
            tv_nsec: 123_456_789,
        };
        let times = Timestamps {
            last_access: time,
            last_modification: time,
        };
        utimensat(CWD, path, &times, AtFlags::SYMLINK_NOFOLLOW).unwrap();
    }

    /// The same file, as far as git's stat check and a person can see.
    fn assert_cloned(from: &Path, to: &Path) {
        let (a, b) = (
            fs::symlink_metadata(from).unwrap(),
            fs::symlink_metadata(to).unwrap(),
        );
        assert_eq!(a.mode(), b.mode(), "{}", to.display());
        assert_eq!(a.len(), b.len(), "{}", to.display());
        assert_eq!(a.dev(), b.dev(), "{}", to.display());
        assert_ne!(a.ino(), b.ino(), "{}", to.display());
        if !a.is_dir() {
            assert_eq!(
                (a.mtime(), a.mtime_nsec()),
                (b.mtime(), b.mtime_nsec()),
                "{}",
                to.display()
            );
        }
        if a.is_symlink() {
            assert_eq!(fs::read_link(from).unwrap(), fs::read_link(to).unwrap());
        } else if a.is_file() {
            assert_eq!(fs::read(from).unwrap(), fs::read(to).unwrap());
        }
    }

    #[test]
    fn a_folder_a_file_and_a_link_are_each_cloned_in_one_call() {
        let root = tempfile::tempdir().unwrap();
        let source = root.path().join("source");
        fs::create_dir_all(source.join("nested")).unwrap();
        fs::write(source.join("plain"), "alpha\n").unwrap();
        fs::write(source.join("nested/run.sh"), "#!/bin/sh\n").unwrap();
        fs::set_permissions(
            source.join("nested/run.sh"),
            fs::Permissions::from_mode(0o755),
        )
        .unwrap();
        symlink("plain", source.join("link")).unwrap();
        symlink("nowhere", source.join("dangling")).unwrap();
        let names = ["plain", "nested/run.sh", "link", "dangling"];
        for name in names {
            backdate(&source.join(name));
        }
        let cloner = native_cloner().unwrap();

        let whole = root.path().join("whole");
        cloner.clone_path(&source, &whole).unwrap();
        for name in names.into_iter().chain(["nested"]) {
            assert_cloned(&source.join(name), &whole.join(name));
        }

        let single = root.path().join("single");
        fs::create_dir(&single).unwrap();
        for name in ["plain", "nested", "link", "dangling"] {
            cloner
                .clone_path(&source.join(name), &single.join(name))
                .unwrap_or_else(|error| panic!("{name}: {error}"));
        }
        for name in names.into_iter().chain(["nested"]) {
            assert_cloned(&source.join(name), &single.join(name));
        }

        // Nothing is ever written over.
        for name in ["plain", "nested", "link"] {
            let error = cloner
                .clone_path(&source.join(name), &single.join(name))
                .unwrap_err();
            assert_eq!(error.kind(), std::io::ErrorKind::AlreadyExists, "{name}");
        }
        fs::write(single.join("plain"), "changed\n").unwrap();
        assert_eq!(fs::read(source.join("plain")).unwrap(), b"alpha\n");
    }
}
