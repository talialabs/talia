//! The files of the copy, beside those of the talia in use: one that is here
//! stays as it is.

use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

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
            let partial = partial(&target);
            fs::copy(&source, &partial).map_err(file("copy", &source))?;
            fs::rename(&partial, &target).map_err(file("move", &source))?;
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

/// Where a file is until it is whole: half of one must not be taken for one that
/// is there.
fn partial(target: &Path) -> PathBuf {
    let mut partial = target.as_os_str().to_owned();
    partial.push(".partial");
    partial.into()
}

/// What became of the definitions of workflows.
#[derive(Debug, Default)]
pub(super) struct Workflows {
    pub copied: usize,
    pub not_copied: Vec<(PathBuf, String)>,
}

/// Copies the definitions of workflows to a folder where nothing runs them.
pub(super) fn workflows(from: &Path, to: &Path) -> Result<Workflows> {
    let mut skipped = Skipped::default();
    let mut found = Workflows::default();
    below(from, to, &mut skipped, &mut found)?;
    found.not_copied.extend(skipped.in_words());
    Ok(found)
}

fn below(from: &Path, to: &Path, skipped: &mut Skipped, found: &mut Workflows) -> Result<()> {
    let entries = match fs::read_dir(from) {
        Ok(entries) => entries,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
        Err(error) if error.kind() == ErrorKind::PermissionDenied => {
            skipped.closed.push(from.to_owned());
            return Ok(());
        }
        Err(error) => return Err(file("read", from)(error)),
    };
    for entry in entries {
        let entry = entry.map_err(file("read", from))?;
        let (source, target) = (entry.path(), to.join(entry.file_name()));
        let kind = entry.file_type().map_err(file("read", &source))?;
        // The packages are made again from the lock file, and are many.
        if entry.file_name() == "node_modules" {
            continue;
        }
        if entry.file_name().to_string_lossy().starts_with(".env") {
            let why = "such a file mostly holds keys, which are not copied";
            found.not_copied.push((source, why.to_owned()));
        } else if kind.is_dir() {
            below(&source, &target, skipped, found)?;
        } else if !kind.is_file() {
            skipped.special.push(source);
        } else if target.symlink_metadata().is_err() {
            fs::create_dir_all(to).map_err(file("create", to))?;
            let partial = partial(&target);
            if copy_file(&source, &partial, skipped)? {
                fs::rename(&partial, &target).map_err(file("move", &source))?;
                found.copied += 1;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workflows_are_copied_without_their_keys() {
        let folder = tempfile::tempdir().unwrap();
        let (from, to) = (folder.path().join("from"), folder.path().join("to"));
        let write = |path: &Path, text: &str| {
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        };
        write(&from.join("daily/index.ts"), "whole");
        write(&from.join("daily/.env.local"), "KEY=made-up");
        write(&from.join("daily/node_modules/x/index.js"), "x");
        write(&from.join("mine.ts"), "theirs");
        std::os::unix::fs::symlink("/etc", from.join("away")).unwrap();
        write(&to.join("mine.ts"), "mine");
        // One that was cut off left this.
        write(&to.join("daily/index.ts.partial"), "wh");

        let found = workflows(&from, &to).unwrap();
        assert_eq!(found.copied, 1);
        let mut names: Vec<&str> = { found.not_copied.iter() }
            .map(|(path, _)| path.file_name().unwrap().to_str().unwrap())
            .collect();
        names.sort_unstable();
        assert_eq!(names, [".env.local", "away"]);
        let read = |path: &str| fs::read_to_string(to.join(path)).unwrap();
        assert_eq!(
            (read("daily/index.ts"), read("mine.ts")),
            ("whole".to_owned(), "mine".to_owned())
        );
        let mut there: Vec<_> = { fs::read_dir(to.join("daily")).unwrap() }
            .map(|entry| entry.unwrap().file_name())
            .collect();
        there.sort();
        assert_eq!(there, ["index.ts"]);
        assert_eq!(workflows(&from, &to).unwrap().copied, 0);
    }
}
