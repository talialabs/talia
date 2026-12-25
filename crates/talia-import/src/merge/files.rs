//! The files of the copy, beside those of the talia in use: one that is here
//! stays as it is.

use std::fs;
use std::io::ErrorKind;
use std::path::Path;

use crate::error::{Result, file};
use crate::files::{Skipped, copy_file};

/// Folders of the state folder that a thread or the look of the app needs.
const FOLDERS: &[&str] = &["themes", "providers/antigravity"];

pub(super) const ATTACHMENTS: &str = "attachments";

/// Moves the files below `from` that are not below `to`, and says how many.
pub(super) fn move_missing(from: &Path, to: &Path) -> Result<usize> {
    let entries = match fs::read_dir(from) {
        Ok(entries) => entries,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(0),
        Err(error) => return Err(file("read", from)(error)),
    };
    let mut moved = 0;
    let mut is_made = to.is_dir();
    for entry in entries {
        let entry = entry.map_err(file("read", from))?;
        let (source, target) = (entry.path(), to.join(entry.file_name()));
        if entry.file_type().map_err(file("read", &source))?.is_dir() {
            moved += move_missing(&source, &target)?;
            continue;
        }
        if target.symlink_metadata().is_ok() {
            continue;
        }
        if !is_made {
            fs::create_dir_all(to).map_err(file("create", to))?;
            // As private as in the copy: some hold what somebody said.
            let rights = fs::metadata(from).map_err(file("look at", from))?;
            fs::set_permissions(to, rights.permissions()).map_err(file("prepare", to))?;
            is_made = true;
        }
        if let Err(error) = fs::rename(&source, &target) {
            if error.kind() != ErrorKind::CrossesDevices {
                return Err(file("move", &source)(error));
            }
            // Half a file must not be taken for one that is there.
            let mut partial = target.as_os_str().to_owned();
            partial.push(".partial");
            let partial = Path::new(&partial);
            fs::copy(&source, partial).map_err(file("copy", &source))?;
            fs::rename(partial, &target).map_err(file("move", &source))?;
        }
        moved += 1;
    }
    Ok(moved)
}

/// Brings the files of the copy in `stage` to `state`; says how many
/// attachments there were that are new.
pub(super) fn bring(stage: &Path, state: &Path) -> Result<usize> {
    for folder in FOLDERS {
        move_missing(&stage.join(folder), &state.join(folder))?;
    }
    move_missing(&stage.join(ATTACHMENTS), &state.join(ATTACHMENTS))
}

/// Copies the definitions of workflows to a folder where nothing runs them.
pub(super) fn workflows(from: &Path, to: &Path) -> Result<bool> {
    let entries = match fs::read_dir(from) {
        Ok(entries) => entries,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(file("read", from)(error)),
    };
    let mut copied = false;
    for entry in entries {
        let entry = entry.map_err(file("read", from))?;
        let (source, target) = (entry.path(), to.join(entry.file_name()));
        let kind = entry.file_type().map_err(file("read", &source))?;
        // The packages are made again from the lock file, and are many.
        if entry.file_name() == "node_modules" {
            continue;
        }
        if kind.is_dir() {
            copied |= workflows(&source, &target)?;
        } else if kind.is_file() && target.symlink_metadata().is_err() {
            fs::create_dir_all(to).map_err(file("create", to))?;
            copied |= copy_file(&source, &target, &mut Skipped::default())?;
        }
    }
    Ok(copied)
}
