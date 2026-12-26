//! The files of the copy, beside those of the talia in use: one that is here
//! stays as it is.

use std::collections::BTreeSet;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

use crate::error::{Result, file};
use crate::files::{Skipped, copy_file};

/// Folders of the state folder that a thread or the look of the app needs.
const FOLDERS: &[&str] = &["themes", "providers/antigravity"];

const ATTACHMENTS: &str = "attachments";
/// Beside the state folder. For the definitions of workflows, which nothing
/// runs there.
pub(super) const WORKFLOWS: &str = "workflows-imported";

/// Files by their place below the state folder; those of [`WORKFLOWS`] by
/// that name.
pub(crate) type Names = BTreeSet<String>;

/// What an import of files works on: what came earlier, and what of the other
/// app is here now.
#[derive(Debug, Default)]
pub(super) struct Noted {
    pub before: Names,
    pub here: Names,
}

fn below(name: &str, entry: &fs::DirEntry) -> String {
    format!("{name}/{}", entry.file_name().to_string_lossy())
}

/// The entries of a folder that may not be there.
fn entries(folder: &Path) -> Result<Vec<fs::DirEntry>> {
    let entries = match fs::read_dir(folder) {
        Ok(entries) => entries,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(file("read", folder)(error)),
    };
    { entries.collect::<Result<_, _>>() }.map_err(file("read", folder))
}

/// Moves the files below `from`, which is the folder `name`, that are not below
/// `to` and were not removed from there, and says how many.
fn move_missing(from: &Path, to: &Path, name: &str, noted: &mut Noted) -> Result<usize> {
    let mut moved = 0;
    let mut is_made = to.is_dir();
    for entry in entries(from)? {
        let (source, target) = (entry.path(), to.join(entry.file_name()));
        let name = below(name, &entry);
        if entry.file_type().map_err(file("read", &source))?.is_dir() {
            moved += move_missing(&source, &target, &name, noted)?;
            continue;
        }
        if target.symlink_metadata().is_ok() {
            noted.here.insert(name);
            continue;
        }
        if noted.before.contains(&name) {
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
        noted.here.insert(name);
        moved += 1;
    }
    Ok(moved)
}

/// Brings the files of the copy in `stage` to `state`; says how many
/// attachments there were that are new.
pub(super) fn bring(stage: &Path, state: &Path, noted: &mut Noted) -> Result<usize> {
    for name in FOLDERS {
        move_missing(&stage.join(name), &state.join(name), name, noted)?;
    }
    let (from, to) = (stage.join(ATTACHMENTS), state.join(ATTACHMENTS));
    move_missing(&from, &to, ATTACHMENTS, noted)
}

/// The names of all files that [`bring`] would bring from `state`, of an import
/// that copied all of them.
pub(crate) fn names(state: &Path) -> Result<Names> {
    fn add(folder: &Path, name: &str, found: &mut Names) -> Result<()> {
        for entry in entries(folder)? {
            let (path, name) = (entry.path(), below(name, &entry));
            match entry.file_type().map_err(file("read", &path))?.is_dir() {
                true => add(&path, &name, found)?,
                false => _ = found.insert(name),
            }
        }
        Ok(())
    }
    let mut found = Names::new();
    for name in FOLDERS.iter().chain([&ATTACHMENTS]) {
        add(&state.join(name), name, &mut found)?;
    }
    Ok(found)
}

/// Those of [`names`] in `stage`, a copy of `state`, that were there at `at`.
pub(super) fn older(stage: &Path, state: &Path, at: &str) -> Result<Names> {
    let mut found = names(stage)?;
    let at = { talia_prims::DateTimeUtc::parse(at) }
        .and_then(|at| u64::try_from(at.millis()).ok())
        .map(|at| UNIX_EPOCH + Duration::from_millis(at));
    found.retain(|name| {
        let written = fs::metadata(state.join(name)).and_then(|file| file.modified());
        written.is_ok_and(|written| at.is_some_and(|at| written <= at))
    });
    Ok(found)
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
pub(super) fn workflows(from: &Path, to: &Path, noted: &mut Noted) -> Result<Workflows> {
    let mut skipped = Skipped::default();
    let mut found = Workflows::default();
    copy_missing(from, to, WORKFLOWS, noted, &mut skipped, &mut found)?;
    found.not_copied.extend(skipped.in_words());
    Ok(found)
}

fn copy_missing(
    from: &Path,
    to: &Path,
    name: &str,
    noted: &mut Noted,
    skipped: &mut Skipped,
    found: &mut Workflows,
) -> Result<()> {
    if fs::read_dir(from).is_err_and(|error| error.kind() == ErrorKind::PermissionDenied) {
        skipped.closed.push(from.to_owned());
        return Ok(());
    }
    for entry in entries(from)? {
        let (source, target) = (entry.path(), to.join(entry.file_name()));
        let name = below(name, &entry);
        let kind = entry.file_type().map_err(file("read", &source))?;
        // The packages are made again from the lock file, and are many.
        if entry.file_name() == "node_modules" {
            continue;
        }
        if entry.file_name().to_string_lossy().starts_with(".env") {
            let why = "such a file mostly holds keys, which are not copied";
            found.not_copied.push((source, why.to_owned()));
        } else if kind.is_dir() {
            copy_missing(&source, &target, &name, noted, skipped, found)?;
        } else if !kind.is_file() {
            skipped.special.push(source);
        } else if target.symlink_metadata().is_ok() {
            noted.here.insert(name);
        } else if !noted.before.contains(&name) {
            fs::create_dir_all(to).map_err(file("create", to))?;
            let partial = partial(&target);
            if copy_file(&source, &partial, skipped)? {
                fs::rename(&partial, &target).map_err(file("move", &source))?;
                noted.here.insert(name);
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

        let mut noted = Noted::default();
        let found = workflows(&from, &to, &mut noted).unwrap();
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
        // The person moved it to where it runs.
        fs::remove_file(to.join("daily/index.ts")).unwrap();
        noted.before = noted.here;
        noted.here = Names::new();
        assert_eq!(workflows(&from, &to, &mut noted).unwrap().copied, 0);
        assert_eq!(
            noted.here.into_iter().collect::<Vec<_>>(),
            ["workflows-imported/mine.ts"]
        );
    }

    #[test]
    fn a_theme_that_was_deleted_here_stays_deleted() {
        let folder = tempfile::tempdir().unwrap();
        let (stage, state) = (folder.path().join("stage"), folder.path().join("state"));
        let make = || {
            for name in ["themes/sea.json", "attachments/one.png"] {
                let path = stage.join(name);
                fs::create_dir_all(path.parent().unwrap()).unwrap();
                fs::write(path, name).unwrap();
            }
        };
        make();
        let all = names(&stage).unwrap();
        let mut noted = Noted::default();
        assert_eq!(bring(&stage, &state, &mut noted).unwrap(), 1);
        assert_eq!(noted.here, all);
        fs::remove_file(state.join("themes/sea.json")).unwrap();
        make();
        let sea = fs::File::open(stage.join("themes/sea.json")).unwrap();
        sea.set_modified(UNIX_EPOCH).unwrap();
        let old = older(&stage, &stage, "2026-12-24T00:00:00.000Z").unwrap();
        assert!(old.contains("themes/sea.json"), "{old:?}");
        assert!(older(&stage, &stage, "").unwrap().is_empty());
        let mut noted = Noted {
            before: all,
            here: Names::new(),
        };
        assert_eq!(bring(&stage, &state, &mut noted).unwrap(), 0);
        assert!(!state.join("themes/sea.json").exists());
        assert!(state.join("attachments/one.png").exists());
    }
}
