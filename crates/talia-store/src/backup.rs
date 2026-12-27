//! A copy of the database from before it is migrated, so that an older talia,
//! which refuses the migrated one, can be gone back to. Upstream's service
//! makes one for an update and puts it back when that fails
//! (`serviceLauncher.ts`); here the server makes it, so that it is also there
//! without the service.

use std::fs::{self, File};
use std::io::{ErrorKind, Write as _};
use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::SystemTime;

use rusqlite::backup::{Backup, StepResult};
use rusqlite::{Connection, ErrorCode, OpenFlags, ffi};

use crate::connection;
use crate::error::{Error, Result, is_busy};
use crate::files::{self, StateDir};
use crate::ownership::OwnerLock;

/// The newest copies that are kept.
const KEPT: usize = 2;

/// Between the database's name and the number of the first migration it does
/// not have yet.
const MARK: &str = ".before-";

/// While a copy is made.
const PARTIAL: &str = ".partial";

/// After the database's name: which copies were made while it was migrated.
const RUN: &str = ".update";

/// After the database's name: the one that an update which failed had
/// migrated, moved out of the way of the copy that was put back.
const ASIDE: &str = ".failed-update";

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

/// Room for a copy that nothing is migrated after: itself, and what the server
/// writes meanwhile.
fn check_room_beside(database: u64, free: u64, directory: &Path) -> Result<()> {
    let needed = database + database / 20;
    if free >= needed {
        return Ok(());
    }
    Err(Error::Backup(format!(
        "Not enough free space to copy the database: {} are needed at {}, {} are free.",
        megabytes(needed),
        directory.display(),
        megabytes(free),
    )))
}

/// What a migration may write beside a copy that shares the database's blocks.
fn check_space_for_clone(database: u64, free: u64) -> bool {
    free >= (database / 10).max(1024 * 1024 * 1024)
}

/// The file that a database is, which can be a link.
fn resolved(database: &Path) -> PathBuf {
    database
        .canonicalize()
        .unwrap_or_else(|_| database.to_owned())
}

fn free_space(directory: &Path) -> std::io::Result<u64> {
    let space = rustix::fs::statvfs(directory)?;
    // Their types differ between Linux and macOS.
    #[allow(clippy::useless_conversion)]
    let (blocks, size) = (u64::from(space.f_bavail), u64::from(space.f_frsize));
    Ok(blocks.saturating_mul(size))
}

/// Copies a file by sharing its blocks, where the file system can
/// ([`can_share_blocks`]): it takes no room until one of the two is written. By
/// `cp`, because closing a descriptor of a database in this process would drop
/// SQLite's locks on it.
pub fn share_blocks(from: &Path, to: &Path) -> bool {
    let mut command = Command::new("cp");
    if cfg!(target_os = "macos") {
        // A clone is a new file there, and `cp` copies in full where it cannot
        // make one.
        let _ = fs::remove_file(to);
        command.arg("-c");
    } else {
        command.arg("--reflink=always");
    }
    let status = command
        .args([from, to])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    status.is_ok_and(|status| status.success())
}

/// Makes `to` a clone of `from`, both in `folder`, or fails. `cp` copies in full
/// on macOS without a word where it cannot clone.
#[cfg(target_os = "macos")]
fn is_cloned(folder: &Path, from: &Path, to: &Path) -> bool {
    use rustix::fs::{CloneFlags, fclonefileat};
    let (Ok(source), Ok(folder)) = (File::open(from), File::open(folder)) else {
        return false;
    };
    fclonefileat(&source, &folder, to, CloneFlags::empty()).is_ok()
}

#[cfg(not(target_os = "macos"))]
fn is_cloned(_: &Path, from: &Path, to: &Path) -> bool {
    share_blocks(from, to)
}

/// Whether files of this folder can share blocks.
pub fn can_share_blocks(directory: &Path) -> bool {
    let Ok(folder) = tempfile::Builder::new()
        .prefix(".clone-probe-")
        .tempdir_in(directory)
    else {
        return false;
    };
    let (from, to) = (folder.path().join("a"), folder.path().join("b"));
    fs::write(&from, [1; 4096]).is_ok() && is_cloned(folder.path(), &from, &to)
}

/// Refuses when the folder has no room for a copy of `database`.
fn check_room(database: &Path, directory: &Path, first: u64) -> Result<()> {
    let bytes = bytes_of(database);
    let free = free_space(directory).map_err(Error::io(format!(
        "Could not see the free space of {}",
        directory.display()
    )))?;
    let free = free.saturating_sub(first);
    if check_space_for_clone(bytes, free) && can_share_blocks(directory) {
        return Ok(());
    }
    check_space(bytes, free, directory)
}

/// Removes the files that SQLite takes for the log of `database`. Looking at a
/// copy makes them.
fn remove_log_of(database: &Path) -> std::io::Result<()> {
    for suffix in ["-wal", "-shm", "-journal"] {
        match fs::remove_file(beside(database, suffix)) {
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

fn beside(database: &Path, suffix: &str) -> PathBuf {
    let mut path = database.as_os_str().to_owned();
    path.push(suffix);
    path.into()
}

/// The names of the copies made since the database was last fully migrated,
/// the first of them first. A server that fails half way copies again when it
/// is started again, and only the first is from before the update.
fn copies_of_run(database: &Path) -> Vec<String> {
    let text = fs::read_to_string(beside(database, RUN)).unwrap_or_default();
    let names: Vec<String> = text.lines().map(str::to_owned).collect();
    // Without its first one it says nothing: that was put back, or removed.
    let is_there = names
        .first()
        .is_some_and(|first| database.with_file_name(first).is_file());
    if is_there { names } else { Vec::new() }
}

fn note_run(database: &Path, directory: &Path, names: &[String]) -> std::io::Result<()> {
    let mut file = tempfile::NamedTempFile::new_in(directory)?;
    file.write_all(names.join("\n").as_bytes())?;
    file.as_file().sync_all()?;
    file.persist(beside(database, RUN))?;
    File::open(directory)?.sync_all()
}

/// Once a database is migrated: removes all copies but the one from before that
/// and the newest of the older ones. After more than one try the copy of the
/// last one stays in the place of the older one: an update that ended half way
/// may be long ago, and then the last is the one from before this update.
pub(crate) fn finish(database: &Path) -> std::io::Result<()> {
    let database = &resolved(database);
    let run_file = beside(database, RUN);
    if !run_file.exists() {
        return Ok(());
    }
    let (Some(directory), Some(name)) = (database.parent(), database.file_name()) else {
        return Ok(());
    };
    let run = copies_of_run(database);
    // First, so that a copy which cannot be removed does not make the next
    // update a part of this one.
    fs::remove_file(run_file)?;
    File::open(directory)?.sync_all()?;
    let (Some(first), Some(last)) = (run.first(), run.last()) else {
        return Ok(());
    };
    let name = name.to_string_lossy();
    let mut others: Vec<(SystemTime, u32, PathBuf)> = Vec::new();
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        let file = entry.file_name();
        let Some((file, number)) = file
            .to_str()
            .and_then(|file| Some((file, number_of(&name, file)?)))
        else {
            continue;
        };
        if file == first || file == last {
            continue;
        }
        // Those of the tries between go before any older one.
        let made = match run.iter().any(|one| one == file) {
            true => SystemTime::UNIX_EPOCH,
            false => entry.metadata()?.modified()?,
        };
        others.push((made, number, entry.path()));
    }
    others.sort();
    let kept = if first == last { KEPT - 1 } else { KEPT - 2 };
    others.truncate(others.len().saturating_sub(kept));
    let mut failed = Ok(());
    for (_, _, path) in others {
        let removed = remove_log_of(&path).and_then(|()| fs::remove_file(path));
        failed = failed.and(removed);
    }
    failed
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

/// A copy that shares the blocks of the database, made while nobody can write.
fn clone(conn: &Connection, database: &Path, target: &Path) -> bool {
    let Ok(database) = database.canonicalize() else {
        return false;
    };
    let checkpoint = "PRAGMA wal_checkpoint(TRUNCATE)";
    let busy = conn.query_row(checkpoint, [], |row| row.get::<_, i64>(0));
    if busy.ok() != Some(0) || conn.execute_batch("BEGIN IMMEDIATE").is_err() {
        return false;
    }
    // Then all of it is in the one file, and stays there until the end of this.
    let log = fs::metadata(files::wal_path(&database));
    let made = log.map_or(true, |log| log.len() == 0) && share_blocks(&database, target);
    let ended = conn.execute_batch("ROLLBACK").is_ok();
    made && ended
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
/// beside it. [`finish`] removes older ones when all is migrated.
pub(crate) fn before_migration(
    conn: &Connection,
    database: &Path,
    migration: u32,
    tell: &mut dyn FnMut(&str),
) -> Result<()> {
    // A link can lead to another disk, and only there the copy can take the place
    // of the database.
    let database = &resolved(database);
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

    check_room(database, directory, 0)?;
    let bytes = bytes_of(database);

    let mut run = copies_of_run(database);
    let own = format!("{name}{MARK}{migration}");
    let target = database.with_file_name(&own);
    let partial = beside(&target, PARTIAL);
    tell(&format!(
        "Copying the database ({}) to {} before migrating it",
        megabytes(bytes),
        target.display()
    ));
    let made = (|| -> std::io::Result<()> {
        File::create(&partial)?.set_permissions(fs::Permissions::from_mode(0o600))?;
        if !clone(conn, database, &partial) {
            check_space(bytes, free_space(directory)?, directory).map_err(std::io::Error::other)?;
            File::create(&partial)?.set_permissions(fs::Permissions::from_mode(0o600))?;
            copy(conn, &partial).map_err(std::io::Error::other)?;
        }
        let file = File::options().write(true).open(&partial)?;
        // A clone has the mode and, on macOS, the time of the database.
        file.set_permissions(fs::Permissions::from_mode(0o600))?;
        rustix::fs::futimens(&file, &NOW)?;
        file.sync_all()?;
        // What is left of an older copy of this name is not this one's.
        remove_log_of(&target)?;
        fs::rename(&partial, &target)?;
        File::open(directory)?.sync_all()?;
        // The last is always the newest, and the first stays the first.
        if run.first() != Some(&own) {
            run.retain(|one| *one != own);
            run.push(own);
        }
        note_run(database, directory, &run)
    })();
    if let Err(error) = made {
        let _ = fs::remove_file(&partial);
        return Err(failed(&error));
    }
    tell("Copied. How to go back to an older talia with it: docs/running.md, Updating");
    Ok(())
}

/// Between the database's name and the time of an import into it.
const IMPORT_MARK: &str = ".before-import-";

/// The copies made before imports into the database, the oldest first.
fn before_imports(directory: &Path, database: &str) -> std::io::Result<Vec<PathBuf>> {
    let mut found = Vec::new();
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        let name = entry.file_name();
        let stamp = { name.to_str() }
            .and_then(|name| name.strip_prefix(database)?.strip_prefix(IMPORT_MARK));
        // Not the logs beside one that somebody looked at.
        if stamp.is_some_and(|stamp| stamp.bytes().all(|byte| byte.is_ascii_alphanumeric())) {
            found.push(entry.path());
        }
    }
    // The stamps are times.
    found.sort();
    Ok(found)
}

/// How the copy before an import is made.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum By {
    /// The connection is the writer's: nobody writes meanwhile, and it takes a
    /// moment.
    Sharing,
    /// The connection is a reader's, and the server goes on writing.
    Copying,
}

/// Copies what `conn` reads to `<database>.before-import-<stamp>` beside the
/// database of `state`, and removes the older ones of these copies but the
/// newest of them and `keep`. A copy that has this stamp already stays. None:
/// blocks cannot be shared here, or not now, and nothing was made.
pub(crate) fn before_import(
    conn: &Connection,
    state: &StateDir,
    stamp: &str,
    keep: &[PathBuf],
    by: By,
) -> Result<Option<PathBuf>> {
    let database = &resolved(&state.database());
    let directory = database.parent().unwrap_or(state.path());
    let failed = Error::io(format!(
        "Could not copy the database before the import, in {}",
        directory.display()
    ));
    let mut target = beside(database, &format!("{IMPORT_MARK}{stamp}"));
    let mut again = 1;
    while target.exists() {
        again += 1;
        target = beside(database, &format!("{IMPORT_MARK}{stamp}x{again}"));
    }
    if by == By::Sharing && !can_share_blocks(directory) {
        return Ok(None);
    }
    let partial = beside(&target, PARTIAL);
    let made = (|| -> std::io::Result<bool> {
        let name = database.file_name().unwrap_or_default().to_string_lossy();
        remove_partial(directory, &name)?;
        let private = fs::Permissions::from_mode(0o600);
        if by == By::Copying {
            check_room_beside(bytes_of(database), free_space(directory)?, directory)
                .map_err(std::io::Error::other)?;
        }
        File::create(&partial)?.set_permissions(private.clone())?;
        match by {
            By::Copying => copy(conn, &partial).map_err(std::io::Error::other)?,
            By::Sharing if !clone(conn, database, &partial) => return Ok(false),
            By::Sharing => {}
        }
        let file = File::options().write(true).open(&partial)?;
        file.set_permissions(private)?;
        file.sync_all()?;
        let older = before_imports(directory, &name)?;
        fs::rename(&partial, &target)?;
        File::open(directory)?.sync_all()?;
        for path in older.iter().rev().skip(KEPT - 1) {
            if !keep.contains(path) {
                remove_log_of(path)?;
                fs::remove_file(path)?;
            }
        }
        Ok(true)
    })();
    if !matches!(made, Ok(true)) {
        let _ = fs::remove_file(&partial);
    }
    Ok(made.map_err(failed)?.then_some(target))
}

const NOW: rustix::fs::Timestamps = rustix::fs::Timestamps {
    last_access: rustix::fs::Timespec {
        tv_sec: 0,
        tv_nsec: rustix::fs::UTIME_NOW,
    },
    last_modification: rustix::fs::Timespec {
        tv_sec: 0,
        tv_nsec: rustix::fs::UTIME_NOW,
    },
};

/// A database that is kept beside the one in use.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Kept {
    pub path: PathBuf,
    pub bytes: u64,
    pub made: SystemTime,
    /// The first migration that it does not have. None: it is the one that a
    /// failed update had migrated.
    pub before: Option<u32>,
    /// A copy that is made again has the same name and is another file.
    file: u64,
}

fn is_aside(database: &str, name: &str) -> bool {
    let rest = name
        .strip_prefix(database)
        .and_then(|rest| rest.strip_prefix(ASIDE));
    rest.is_some_and(|rest| {
        rest.is_empty()
            || rest.strip_prefix('-').is_some_and(|number| {
                !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit())
            })
    })
}

/// The databases that are kept beside the one of `state`, the oldest first.
pub fn kept(state: &StateDir) -> Result<Vec<Kept>> {
    let database = resolved(&state.database());
    let name = database.file_name().unwrap_or_default().to_string_lossy();
    let directory = database.parent().unwrap_or(state.path());
    let failed = || format!("Could not look into {}", directory.display());
    let in_use = fs::metadata(&database).map(|found| found.ino()).ok();
    let mut kept = Vec::new();
    let entries = match fs::read_dir(directory) {
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(kept),
        entries => entries.map_err(Error::io(failed()))?,
    };
    for entry in entries {
        let entry = entry.map_err(Error::io(failed()))?;
        let file = entry.file_name();
        let Some(file) = file.to_str() else { continue };
        let before = number_of(&name, file);
        if before.is_none() && !is_aside(&name, file) {
            continue;
        }
        let metadata = entry.metadata().map_err(Error::io(failed()))?;
        // The second name of the one in use, after a power cut in `put_back`.
        if in_use == Some(metadata.ino()) {
            continue;
        }
        kept.push(Kept {
            path: entry.path(),
            bytes: metadata.len(),
            made: metadata.modified().map_err(Error::io(failed()))?,
            before,
            file: metadata.ino(),
        });
    }
    kept.sort_by_key(|one| (one.made, one.before));
    Ok(kept)
}

fn last_migration_of(database: &Path) -> Result<u32> {
    let conn = connection::open(database, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let last = "SELECT COALESCE(MAX(migration_id), 0) FROM effect_sql_migrations";
    Ok(conn.query_row(last, [], |row| row.get(0))?)
}

/// The last migration that the database of `state` has, also one that this
/// build does not know. None when there is no database.
pub fn last_migration(state: &StateDir) -> Result<Option<u32>> {
    let database = state.database();
    if !database.exists() {
        return Ok(None);
    }
    last_migration_of(&database).map(Some)
}

/// How large the database of `state` is, with its log.
pub fn database_bytes(state: &StateDir) -> u64 {
    bytes_of(&resolved(&state.database()))
}

/// Refuses when there is no room for the copy that a server makes before it
/// migrates this database, once `first` bytes more are written there.
pub fn check_room_for_copy(state: &StateDir, first: u64) -> Result<()> {
    let database = resolved(&state.database());
    check_room(&database, database.parent().unwrap_or(state.path()), first)
}

/// Puts everything into the one file of the database, which fails while
/// anybody has it open.
fn fold(database: &Path) -> Result<()> {
    let in_use = || Error::Backup(format!("Another program has {} open.", database.display()));
    let conn = connection::open(database, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    let folded = (|| -> rusqlite::Result<bool> {
        conn.execute_batch("PRAGMA locking_mode = EXCLUSIVE")?;
        let mode: String = conn.query_row("PRAGMA journal_mode = DELETE", [], |row| row.get(0))?;
        // A database that had no log is not locked until here.
        conn.execute_batch("BEGIN EXCLUSIVE; COMMIT")?;
        Ok(mode == "delete")
    })();
    match folded {
        Ok(true) => {}
        Ok(false) => return Err(in_use()),
        Err(error) if is_busy(&error) => return Err(in_use()),
        Err(error) if error.sqlite_error_code() == Some(ErrorCode::DiskFull) => {
            return Err(Error::Backup(
                "The disk is full, free some space.".to_owned(),
            ));
        }
        Err(error) => return Err(error.into()),
    }
    conn.close().map_err(|(_, error)| error)?;
    let log = fs::metadata(files::wal_path(database));
    if log.is_ok_and(|log| log.len() > 0) {
        return Err(in_use());
    }
    Ok(())
}

/// Puts the database back that a server copied before it migrated it, after
/// that server failed to start. `last` is the migration it had before, and
/// `made` are the copies since then. The migrated database is not removed, but
/// kept beside it; gives where. None: the database is still at `last`. An error
/// leaves it as it was.
pub fn put_back(state: &StateDir, made: &[Kept], last: u32) -> Result<Option<PathBuf>> {
    // While this is held no server starts.
    let _lock = OwnerLock::acquire(state)?;
    // SQLite has its log beside the file, not beside a link to it.
    let database = resolved(&state.database());
    if last_migration_of(&database)? == last {
        return Ok(None);
    }
    let from_before = |copy: &&Kept| {
        copy.before.is_some() && last_migration_of(&copy.path).is_ok_and(|has| has == last)
    };
    let Some(copy) = made.iter().find(from_before) else {
        return Err(Error::Backup(
            "There is no copy from before the update.".to_owned(),
        ));
    };
    let failed = |what: &Path| format!("Could not put {} back", what.display());
    fold(&database)?;

    // One from an earlier update is never written over: it can have threads that
    // are nowhere else.
    let aside = |number: u32| {
        let more = match number {
            1 => String::new(),
            number => format!("-{number}"),
        };
        beside(&database, &format!("{ASIDE}{more}"))
    };
    let moved = (|| -> std::io::Result<PathBuf> {
        // At each moment the database is there, whole: first the migrated one
        // under two names, then the copy takes the place of one of them.
        let mut number = 1;
        let aside = loop {
            let aside = aside(number);
            match fs::hard_link(&database, &aside) {
                Err(error) if error.kind() == ErrorKind::AlreadyExists => number += 1,
                made => break made.map(|()| aside)?,
            }
        };
        let folder = database.parent().unwrap_or(Path::new("/"));
        let sync = || File::open(folder)?.sync_all();
        let replaced = (|| {
            sync()?;
            fs::set_permissions(&copy.path, fs::metadata(&database)?.permissions())?;
            // Looking at them made these, and both are folded.
            for log in ["-wal", "-journal"] {
                if fs::metadata(beside(&database, log)).is_ok_and(|found| found.len() > 0) {
                    return Err(std::io::Error::other(
                        "another program writes to the database",
                    ));
                }
            }
            remove_log_of(&copy.path)?;
            remove_log_of(&database)?;
            fs::rename(&copy.path, &database)
        })();
        if replaced.is_err() {
            let _ = fs::remove_file(&aside);
        }
        replaced?;
        sync()?;
        Ok(aside)
    })();
    let aside = moved.map_err(Error::io(failed(&copy.path)))?;
    // Made by later tries of the same server, half migrated.
    for later in made.iter().filter(|one| *one != copy) {
        if later.before.is_some() {
            let _ = remove_log_of(&later.path);
            let _ = fs::remove_file(&later.path);
        }
    }
    let _ = fs::remove_file(beside(&database, RUN));
    Ok(Some(aside))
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
    fn a_clone_needs_room_for_the_migration_alone() {
        const GB: u64 = 1024 * 1024 * 1024;
        assert!(check_space_for_clone(5 * GB, GB));
        assert!(!check_space_for_clone(5 * GB, GB - 1));
        assert!(!check_space_for_clone(20 * GB, 2 * GB - 1));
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
