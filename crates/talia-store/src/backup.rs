//! A copy of the database from before it is migrated, so that an older talia,
//! which refuses the migrated one, can be gone back to. Upstream keeps none.

use std::ffi::OsString;
use std::fs::{self, File};
use std::io::ErrorKind;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use rusqlite::backup::{Backup, StepResult};
use rusqlite::{Connection, ffi};

use crate::error::{Error, Result};
use crate::files;

/// The newest copies that are kept.
const KEPT: usize = 2;

/// Between the database's name and the number of the first migration it does
/// not have yet.
const MARK: &str = ".before-";

/// While a copy is made.
const PARTIAL: &str = ".partial";

fn megabytes(bytes: u64) -> String {
    format!("{} MB", bytes.div_ceil(1024 * 1024))
}

/// The database with its write-ahead log.
fn bytes_of(database: &Path) -> u64 {
    let size = |path: &Path| fs::metadata(path).map_or(0, |found| found.len());
    size(database) + size(&files::wal_path(database))
}

/// Room for the copy and for what migrating writes meanwhile, as
/// `talia import` asks for.
fn check_space(database: u64, free: u64, directory: &Path) -> Result<()> {
    let needed = database + database / 2;
    if free >= needed {
        return Ok(());
    }
    Err(Error::Backup(format!(
        "Not enough free space to copy the database before migrating it: {} are needed at {}, \
         {} are free. Free some space and start again; nothing was changed.",
        megabytes(needed),
        directory.display(),
        megabytes(free),
    )))
}

/// Removes the files that SQLite takes for the log of `database`. Looking at a
/// copy makes them.
fn remove_log_of(database: &Path) -> std::io::Result<()> {
    for suffix in ["-wal", "-shm", "-journal"] {
        let mut beside = database.as_os_str().to_owned();
        beside.push(suffix);
        match fs::remove_file(beside) {
            Err(error) if error.kind() != ErrorKind::NotFound => return Err(error),
            _ => {}
        }
    }
    Ok(())
}

/// The number in the name of a copy of `database`.
fn number_of(database: &str, name: &str) -> Option<u32> {
    let digits = name.strip_prefix(database)?.strip_prefix(MARK)?;
    let plain = !digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit());
    plain.then(|| digits.parse().ok()).flatten()
}

/// Removes all copies but `made` and the newest of the others.
fn prune(directory: &Path, database: &str, made: &Path) -> std::io::Result<()> {
    let mut copies: Vec<(SystemTime, u32, PathBuf)> = Vec::new();
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        let name = entry.file_name();
        let number = name.to_str().and_then(|name| number_of(database, name));
        if let Some(number) = number
            && entry.path() != made
        {
            copies.push((entry.metadata()?.modified()?, number, entry.path()));
        }
    }
    copies.sort();
    let extra = copies.len().saturating_sub(KEPT - 1);
    for (.., path) in copies.into_iter().take(extra) {
        remove_log_of(&path)?;
        fs::remove_file(path)?;
    }
    Ok(())
}

/// What a copy that was cut off left, and the journal beside it.
fn remove_partial(directory: &Path, database: &str) -> std::io::Result<()> {
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        let name = entry.file_name();
        let ours = name.to_str().is_some_and(|name| {
            name.strip_prefix(database)
                .is_some_and(|rest| rest.starts_with(MARK) && rest.contains(PARTIAL))
        });
        if ours {
            fs::remove_file(entry.path())?;
        }
    }
    Ok(())
}

/// All pages in one step, as one state of the database.
fn copy(from: &Connection, target: &Path) -> rusqlite::Result<()> {
    // Made here so that it is never readable by others, not even half made.
    let mut to = Connection::open(target)?;
    let backup = Backup::new(from, &mut to)?;
    match backup.step(-1)? {
        StepResult::Done => Ok(()),
        _ => Err(rusqlite::Error::SqliteFailure(
            ffi::Error::new(ffi::SQLITE_BUSY),
            Some("it stayed locked by another program".to_owned()),
        )),
    }
}

/// Copies the database that `conn` has open to `<database>.before-<migration>`
/// beside it, and keeps the newest two such copies.
pub(crate) fn before_migration(
    conn: &Connection,
    database: &Path,
    migration: u32,
    tell: &mut dyn FnMut(&str),
) -> Result<()> {
    let (Some(directory), Some(name)) = (database.parent(), database.file_name()) else {
        return Ok(());
    };
    let shown = directory.display().to_string();
    let failed = |cause: &dyn std::fmt::Display| {
        Error::Backup(format!(
            "Could not copy the database before migrating it, in {shown}: {cause}. Nothing was \
             migrated."
        ))
    };
    let name = name.to_string_lossy().into_owned();
    remove_partial(directory, &name).map_err(|error| failed(&error))?;

    let bytes = bytes_of(database);
    let space = rustix::fs::statvfs(directory).map_err(|error| failed(&error))?;
    check_space(
        bytes,
        space.f_bavail.saturating_mul(space.f_frsize),
        directory,
    )?;

    let mut target = OsString::from(database);
    target.push(format!("{MARK}{migration}"));
    let target = PathBuf::from(target);
    let mut partial = target.clone().into_os_string();
    partial.push(PARTIAL);
    let partial = PathBuf::from(partial);
    tell(&format!(
        "Copying the database ({}) to {} before migrating it",
        megabytes(bytes),
        target.display()
    ));
    let made = (|| -> std::io::Result<()> {
        File::create(&partial)?.set_permissions(fs::Permissions::from_mode(0o600))?;
        copy(conn, &partial).map_err(std::io::Error::other)?;
        File::open(&partial)?.sync_all()?;
        // What is left of an older copy of this name is not this one's.
        remove_log_of(&target)?;
        fs::rename(&partial, &target)?;
        File::open(directory)?.sync_all()
    })();
    if let Err(error) = made {
        let _ = fs::remove_file(&partial);
        return Err(failed(&error));
    }
    if let Err(error) = prune(directory, &name, &target) {
        tracing::warn!(%error, "could not remove older copies of the database");
    }
    tell("Copied. How to go back to an older talia with it: docs/running.md, Updating");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_copy_needs_room_for_itself_and_the_migration() {
        const MB: u64 = 1024 * 1024;
        check_space(100 * MB, 150 * MB, Path::new("/d")).unwrap();
        let error = check_space(100 * MB, 149 * MB, Path::new("/d")).unwrap_err();
        assert_eq!(
            error.to_string(),
            "Not enough free space to copy the database before migrating it: 150 MB are needed \
             at /d, 149 MB are free. Free some space and start again; nothing was changed."
        );
    }

    #[test]
    fn only_copies_are_taken_for_copies() {
        let number = |name| number_of("statev2.sqlite", name);
        assert_eq!(number("statev2.sqlite.before-170"), Some(170));
        for other in [
            "statev2.sqlite",
            "statev2.sqlite.before-",
            "statev2.sqlite.before-170.partial",
            "statev2.sqlite.before-170-wal",
            "statev2.sqlite.before-+1",
            "other.sqlite.before-170",
        ] {
            assert_eq!(number(other), None, "{other}");
        }
    }
}
