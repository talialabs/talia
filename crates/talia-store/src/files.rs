//! Where the databases live, and what happens to the files before the database
//! is opened.

use std::fs;
use std::io::ErrorKind;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use rusqlite::{Connection, OpenFlags};

use crate::connection;
use crate::error::{Error, Result};

/// The files of one server's state directory, `<home>/userdata` or
/// `<home>/dev`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StateDir(PathBuf);

impl StateDir {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        StateDir(path.into())
    }

    pub fn path(&self) -> &Path {
        &self.0
    }

    /// The database a server writes.
    pub fn database(&self) -> PathBuf {
        self.0.join("statev2.sqlite")
    }

    /// The database of V1 servers, copied once and left as it is.
    pub fn legacy_database(&self) -> PathBuf {
        self.0.join("state.sqlite")
    }

    /// Held by the server that owns the database.
    pub fn owner_lock(&self) -> PathBuf {
        self.0.join("server-owner.sqlite")
    }

    /// Creates the directory, readable by its owner alone.
    pub fn create(&self) -> Result<()> {
        let context = || format!("Could not prepare {}", self.0.display());
        fs::create_dir_all(&self.0).map_err(Error::io(context()))?;
        if !self.database().exists() {
            mark_no_copy_on_write(&self.0);
        }
        fs::set_permissions(&self.0, fs::Permissions::from_mode(0o700))
            .map_err(Error::io(context()))
    }
}

/// SQLite rewrites pages in place, which fragments copy-on-write files on
/// btrfs; files created in a No_COW directory inherit the flag.
fn mark_no_copy_on_write(directory: &Path) {
    const BTRFS_MAGIC: u64 = 0x9123_683e;
    if !rustix::fs::statfs(directory).is_ok_and(|fs| fs.f_type as u64 == BTRFS_MAGIC) {
        return;
    }
    let marked = Command::new("chattr")
        .arg("+C")
        .arg(directory)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    if !marked.is_ok_and(|status| status.success()) {
        tracing::debug!(directory = %directory.display(), "could not set No_COW");
    }
}

/// Refuses to start a new database over one that went missing: a write-ahead
/// log with content, or a dangling link, shows there was one. The import asks
/// the same of what it is to read.
///
/// # Errors
///
/// There was a database at `database`.
pub fn refuse_if_missing(database: &Path) -> Result<()> {
    let link = fs::symlink_metadata(database);
    let reason = if link.is_ok_and(|metadata| metadata.is_symlink()) {
        "its link points to a missing file"
    } else {
        match fs::metadata(wal_path(database)) {
            Ok(wal) if wal.len() == 0 => return Ok(()),
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
            // A log that cannot be inspected may well hold commits.
            _ => "its write-ahead log may contain committed changes",
        }
    };
    Err(Error::MissingDatabase {
        path: database.to_owned(),
        reason: reason.to_owned(),
    })
}

pub(crate) fn wal_path(database: &Path) -> PathBuf {
    let mut path = database.as_os_str().to_owned();
    path.push("-wal");
    PathBuf::from(path)
}

/// Copies a V1 database to where this server's database goes, when there is
/// none yet. Its legacy tables stay the source for the lazy transcript import.
pub(crate) fn import_legacy_database(state: &StateDir) -> Result<()> {
    if let Err(error) = remove_abandoned_copies(state.path()) {
        tracing::warn!(%error, "could not remove abandoned database copies");
    }
    let (destination, source) = (state.database(), state.legacy_database());
    if destination.exists() || !source.exists() {
        return Ok(());
    }
    refuse_if_missing(&destination)?;

    let failed = |cause: &dyn std::fmt::Display| {
        Error::Migration(format!(
            "Could not copy the V1 database at {} to {}: {cause}. The V1 database has not been \
             migrated.",
            source.display(),
            destination.display()
        ))
    };
    let temporary = tempfile::Builder::new()
        .prefix(&format!(".v2-import-{}-", std::process::id()))
        .rand_bytes(6)
        .tempdir_in(state.path())
        .map_err(|error| failed(&error))?;
    let snapshot = temporary.path().join("snapshot.sqlite");
    snapshot_into(&source, &snapshot).map_err(|error| failed(&error))?;
    // Check the exact snapshot before it can become the permanent database.
    connection::check_database_file(&snapshot).map_err(|error| match error {
        Error::Migration(_) => error,
        other => failed(&other),
    })?;
    match fs::hard_link(&snapshot, &destination) {
        Err(error) if error.kind() != ErrorKind::AlreadyExists => Err(failed(&error)),
        _ => Ok(()),
    }
}

/// `VACUUM INTO` compacts the copy and turns incremental vacuum on, which a
/// page backup of a V1 file would not.
fn snapshot_into(source: &Path, snapshot: &Path) -> rusqlite::Result<()> {
    let database = connection::open(source, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let auto_vacuum: i64 = database.query_row("PRAGMA auto_vacuum", [], |row| row.get(0))?;
    if auto_vacuum == 0 {
        database.execute_batch("PRAGMA auto_vacuum = INCREMENTAL")?;
    }
    vacuum_into(&database, snapshot)
}

pub(crate) fn vacuum_into(database: &Connection, destination: &Path) -> rusqlite::Result<()> {
    let Some(destination) = destination.to_str() else {
        return Err(rusqlite::Error::InvalidPath(destination.to_owned()));
    };
    database.execute("VACUUM INTO ?1", [destination])?;
    Ok(())
}

/// Removes copies a crashed import left. Older names carry no process id.
fn remove_abandoned_copies(directory: &Path) -> std::io::Result<()> {
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(rest) = name.to_str().and_then(|n| n.strip_prefix(".v2-import-")) else {
            continue;
        };
        let (pid, suffix) = match rest.split_once('-') {
            Some((pid, suffix)) => (Some(pid), suffix),
            None => (None, rest),
        };
        let abandoned = suffix.len() == 6
            && suffix.bytes().all(|b| b.is_ascii_alphanumeric())
            && pid.is_none_or(|pid| {
                !pid.is_empty() && pid.bytes().all(|b| b.is_ascii_digit()) && !process_is_alive(pid)
            });
        if abandoned {
            fs::remove_dir_all(entry.path())?;
        }
    }
    Ok(())
}

fn process_is_alive(pid: &str) -> bool {
    let Some(pid) = pid.parse().ok().and_then(rustix::process::Pid::from_raw) else {
        return false;
    };
    match rustix::process::test_kill_process(pid) {
        Ok(()) => true,
        Err(error) => error == rustix::io::Errno::PERM,
    }
}
