//! Old files in two folders of the server's own (`cleanFiles` in
//! `storageCleanup.ts`): what agents saved from the browser, and logs that were
//! rotated.

use std::ffi::OsStr;
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::Path;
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

/// Removes what was last written before `before` (milliseconds), for as long as
/// `goes_on`. `root` has to be a folder of its own really inside `home`; links
/// are neither removed nor followed. What was removed counts even when it fails.
/// A dry run only counts.
pub fn remove_old(
    home: &Path,
    root: &Path,
    which: Files,
    before: i64,
    dry_run: bool,
    goes_on: &dyn Fn() -> bool,
    removed: &mut Removed,
) -> io::Result<()> {
    let is_link = match std::fs::symlink_metadata(root) {
        Ok(found) => found.is_symlink(),
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    let real = std::fs::canonicalize(root)?;
    let home = std::fs::canonicalize(home)?;
    if is_link || real == home || !real.starts_with(&home) {
        return Ok(());
    }
    let before = UNIX_EPOCH + Duration::from_millis(u64::try_from(before).unwrap_or(0));
    visit(&real, which, before, dry_run, goes_on, removed)
}

fn visit(
    folder: &Path,
    which: Files,
    before: SystemTime,
    dry_run: bool,
    goes_on: &dyn Fn() -> bool,
    removed: &mut Removed,
) -> io::Result<()> {
    for entry in std::fs::read_dir(folder)? {
        let entry = entry?;
        // Of a link itself, which is neither a folder nor a file.
        let found = match entry.metadata() {
            // The log is rotated meanwhile.
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            found => found?,
        };
        if found.is_dir() && which == Files::RotatedLogs {
            visit(&entry.path(), which, before, dry_run, goes_on, removed)?;
            continue;
        }
        let is_one = which == Files::All || is_rotated(&entry.file_name());
        if !found.is_file() || !is_one || found.modified()? >= before {
            continue;
        }
        if !goes_on() {
            return Ok(());
        }
        if !dry_run {
            std::fs::remove_file(entry.path())?;
        }
        removed.files += 1;
        if found.nlink() == 1 {
            removed.bytes += found.blocks() * 512;
        }
    }
    Ok(())
}
