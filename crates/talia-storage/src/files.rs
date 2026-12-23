//! Old files in two folders of the server's own (`cleanFiles` in
//! `storageCleanup.ts`): what agents saved from the browser, and logs that were
//! rotated or whose thread was deleted.

use std::collections::HashSet;
use std::ffi::OsStr;
use std::fs::Metadata;
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Files {
    /// Every file straight in the folder.
    All,
    /// `name.log.1` and `name.ndjson.1`, in folders below too. The current log
    /// has no number.
    RotatedLogs,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Removed {
    pub files: u64,
    pub bytes: u64,
}

fn is_rotated(name: &OsStr) -> bool {
    let name = name.to_string_lossy();
    let Some((log, number)) = name.rsplit_once('.') else {
        return false;
    };
    let is_number = !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit());
    // `.` starts the ending, so a file only called `log` is none.
    is_number && (log.ends_with(".log") || log.ends_with(".ndjson"))
}

/// Logs without a number that may go too. They are only looked for: removing
/// them is [`remove_found`]'s, once their threads are locked.
#[derive(Debug, Default)]
pub struct Others {
    /// Their names below the folder.
    pub names: HashSet<PathBuf>,
    /// Those of them that are old enough.
    pub found: Vec<PathBuf>,
}

/// `root` as it really is, if it is a folder of its own inside `home`.
fn own_folder(home: &Path, root: &Path) -> io::Result<Option<PathBuf>> {
    let is_link = match std::fs::symlink_metadata(root) {
        Ok(found) => found.is_symlink(),
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let real = std::fs::canonicalize(root)?;
    let home = std::fs::canonicalize(home)?;
    Ok((!is_link && real != home && real.starts_with(&home)).then_some(real))
}

/// What a walk over a folder is after.
struct Walk<'a> {
    top: PathBuf,
    which: Files,
    before: SystemTime,
    dry_run: bool,
    goes_on: &'a dyn Fn() -> bool,
}

fn time(millis: i64) -> SystemTime {
    UNIX_EPOCH + Duration::from_millis(u64::try_from(millis).unwrap_or(0))
}

/// Removes, or in a dry run only counts, one file.
fn take(path: &Path, found: &Metadata, dry_run: bool, removed: &mut Removed) -> io::Result<()> {
    if !dry_run {
        std::fs::remove_file(path)?;
    }
    removed.files += 1;
    if found.nlink() == 1 {
        removed.bytes += found.blocks() * 512;
    }
    Ok(())
}

/// Removes what was last written before `before` (milliseconds), for as long as
/// `goes_on`. `root` has to be a folder of its own really inside `home`; links
/// are neither removed nor followed. What was removed counts even when it fails.
/// A dry run only counts.
#[allow(clippy::too_many_arguments)]
pub fn remove_old(
    home: &Path,
    root: &Path,
    which: Files,
    before: i64,
    dry_run: bool,
    goes_on: &dyn Fn() -> bool,
    others: &mut Others,
    removed: &mut Removed,
) -> io::Result<()> {
    let Some(top) = own_folder(home, root)? else {
        return Ok(());
    };
    let walk = Walk {
        top,
        which,
        before: time(before),
        dry_run,
        goes_on,
    };
    visit(&walk.top, &walk, others, removed)
}

fn visit(folder: &Path, walk: &Walk, others: &mut Others, removed: &mut Removed) -> io::Result<()> {
    for entry in std::fs::read_dir(folder)? {
        let entry = entry?;
        // Of a link itself, which is neither a folder nor a file.
        let found = match entry.metadata() {
            // The log is rotated meanwhile.
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            found => found?,
        };
        if found.is_dir() && walk.which == Files::RotatedLogs {
            visit(&entry.path(), walk, others, removed)?;
            continue;
        }
        let path = entry.path();
        let is_one = walk.which == Files::All || is_rotated(&entry.file_name());
        let other = (path.strip_prefix(&walk.top).ok())
            .filter(|name| others.names.contains(*name))
            .map(Path::to_owned);
        if !found.is_file() || !(is_one || other.is_some()) || found.modified()? >= walk.before {
            continue;
        }
        if let Some(name) = other {
            others.found.push(name);
            continue;
        }
        if !(walk.goes_on)() {
            return Ok(());
        }
        take(&path, &found, walk.dry_run, removed)?;
    }
    Ok(())
}

/// Removes the [`Others`] that were found, each only if it still is a file of
/// that name, not reached through a link, and still old enough. `gone` gets the
/// names of those that did go, also when it fails.
#[allow(clippy::too_many_arguments)]
pub fn remove_found(
    home: &Path,
    root: &Path,
    names: &[PathBuf],
    before: i64,
    dry_run: bool,
    goes_on: &dyn Fn() -> bool,
    gone: &mut Vec<PathBuf>,
    removed: &mut Removed,
) -> io::Result<()> {
    let Some(top) = own_folder(home, root)? else {
        return Ok(());
    };
    let is_missing = |error: &io::Error| error.kind() == io::ErrorKind::NotFound;
    for name in names {
        let path = top.join(name);
        let found = match std::fs::symlink_metadata(&path) {
            Err(error) if is_missing(&error) => continue,
            found => found?,
        };
        if !found.is_file() || found.modified()? >= time(before) {
            continue;
        }
        // Not reached through a folder that has become a link.
        let real = match std::fs::canonicalize(&path) {
            Err(error) if is_missing(&error) => continue,
            real => real?,
        };
        if real != path {
            continue;
        }
        if !goes_on() {
            return Ok(());
        }
        take(&path, &found, dry_run, removed)?;
        gone.push(name.clone());
    }
    Ok(())
}
