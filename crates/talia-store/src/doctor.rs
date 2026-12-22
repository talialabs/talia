//! What `talia doctor` does to a database (upstream
//! `persistence/DatabaseMaintenance.ts`): look at it, rewrite it, and delete the
//! one from before 0.1.0. The rewrite holds the owner lock, so no server runs
//! meanwhile; the removal, as upstream's, only needs the old database to itself.
//! The removal deletes what may be a person's only copy, so it asks for more
//! than upstream's: whatever cannot be checked is a reason to keep the file.
//! Everything of the command that deletes is in this file.

use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use rusqlite::{Connection, OpenFlags};

use crate::error::is_busy;
use crate::ownership::OwnerLock;
use crate::reclaim;
use crate::{DatabaseSize, Error, RewriteError, StateDir, connection};

#[derive(Debug, thiserror::Error)]
pub enum DoctorError {
    #[error("No existing talia database was found in this data directory.")]
    Missing,
    /// A server or another program has the current database open.
    #[error("Stop the talia server before repairing the database.")]
    InUse,
    /// The old database is open: no talia server holds that one.
    #[error(
        "T3 Code from before 0.1.0, or another program, has the old database open. Stop it first; \
         do not delete the file by hand."
    )]
    LegacyInUse,
    #[error(
        "The old database holds threads of the new format, so it is not one from before 0.1.0. \
         Keep it."
    )]
    NewFormat,
    #[error(
        "The current database is damaged, so the old database may hold the only readable copy. \
         Keep it. ({0})"
    )]
    CurrentDamaged(String),
    #[error("Could not read the database. Check that this user can open it.")]
    Inspect(#[source] Error),
    #[error(
        "Database compaction failed. Check that no other process has the database open and \
         enough disk space is available."
    )]
    Compact(#[source] RewriteError),
    /// Too little room, or no way to tell how much there is.
    #[error(transparent)]
    Room(RewriteError),
    #[error(
        "The current database is missing legacy records. {0} Keep the old database for recovery."
    )]
    Unmigrated(LegacyOnly),
    #[error("Could not compare the two databases. Keep the old one. ({0})")]
    Compare(#[source] Error),
    #[error("Could not delete the old database at {}: {}", .0.display(), .1)]
    Delete(PathBuf, #[source] std::io::Error),
    /// The database is newer than this build, or damaged.
    #[error(transparent)]
    Store(Error),
}

/// Records that only the database from before 0.1.0 has.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LegacyOnly {
    pub projects: i64,
    pub threads: i64,
    /// Written or changed, in a thread both know, since the move to the new
    /// database: an old version went on with it, and the two never meet.
    pub messages: i64,
}

impl std::fmt::Display for LegacyOnly {
    /// Upstream's two counts, and the messages when there are some.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Projects missing: {}. Threads missing: {}.",
            self.projects, self.threads
        )?;
        if self.messages > 0 {
            write!(f, " Messages missing: {}.", self.messages)?;
        }
        Ok(())
    }
}

/// Why the two databases were not compared.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unchecked {
    /// The old one holds threads of the new format.
    NewFormat,
    Unreadable,
}

#[derive(Debug, Clone, Copy)]
pub struct Inspection {
    pub size: DatabaseSize,
    /// How big the database from before 0.1.0 is, if it is there.
    pub legacy_bytes: Option<u64>,
    /// `None` when there is no database from before 0.1.0.
    pub legacy_only: Option<Result<LegacyOnly, Unchecked>>,
}

fn open(path: &Path, flags: OpenFlags) -> Result<Connection, Error> {
    Ok(connection::open(path, flags)?)
}

fn attach(conn: &Connection, current: &Path) -> Result<(), Error> {
    let current = current.to_string_lossy();
    conn.execute("ATTACH DATABASE ?1 AS current_v2", [current.as_ref()])?;
    Ok(())
}

fn legacy_only(conn: &Connection) -> Result<LegacyOnly, Error> {
    Ok(conn.query_row(
        "SELECT \
           (SELECT COUNT(*) FROM main.projection_projects legacy \
             WHERE legacy.deleted_at IS NULL AND NOT EXISTS ( \
               SELECT 1 FROM current_v2.projection_projects current \
               WHERE current.project_id = legacy.project_id)), \
           (SELECT COUNT(*) FROM main.projection_threads legacy \
             WHERE legacy.deleted_at IS NULL AND NOT EXISTS ( \
               SELECT 1 FROM current_v2.orchestration_v2_projection_threads current \
               WHERE current.thread_id = legacy.thread_id)), \
           (SELECT COUNT(*) FROM main.projection_thread_messages message \
             JOIN main.projection_threads legacy USING (thread_id) \
             WHERE legacy.deleted_at IS NULL AND EXISTS ( \
               SELECT 1 FROM current_v2.orchestration_v2_projection_threads current \
               WHERE current.thread_id = message.thread_id AND current.deleted_at IS NULL) \
             AND NOT EXISTS ( \
               SELECT 1 FROM current_v2.projection_thread_messages copy \
               WHERE copy.message_id = message.message_id \
                 AND copy.updated_at IS message.updated_at))",
        [],
        |row| {
            Ok(LegacyOnly {
                projects: row.get(0)?,
                threads: row.get(1)?,
                messages: row.get(2)?,
            })
        },
    )?)
}

/// Whether the old database is one of the new format after all.
fn new_format(conn: &Connection) -> Result<bool, Error> {
    Ok(conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM main.sqlite_schema \
         WHERE name = 'orchestration_v2_projection_threads')",
        [],
        |row| row.get(0),
    )?)
}

fn compare(legacy: &Path, current: &Path) -> Result<LegacyOnly, Unchecked> {
    let unreadable = |_| Unchecked::Unreadable;
    let conn = open(legacy, OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(unreadable)?;
    if new_format(&conn).map_err(unreadable)? {
        return Err(Unchecked::NewFormat);
    }
    attach(&conn, current).map_err(unreadable)?;
    legacy_only(&conn).map_err(unreadable)
}

/// What there is to repair. Reads only, so a server may be running.
pub fn inspect(state: &StateDir) -> Result<Inspection, DoctorError> {
    let database = state.database();
    if !database.exists() {
        return Err(DoctorError::Missing);
    }
    let read = OpenFlags::SQLITE_OPEN_READ_ONLY;
    let size = open(&database, read)
        .and_then(|conn| Ok(reclaim::size(&conn)?))
        .map_err(DoctorError::Inspect)?;
    let legacy = state.legacy_database();
    let legacy_bytes = fs::metadata(&legacy).ok().map(|file| file.len());
    let legacy_only = legacy_bytes.map(|_| compare(&legacy, &database));
    Ok(Inspection {
        size,
        legacy_bytes,
        legacy_only,
    })
}

/// Refused while any other connection has the file open; one that only idles
/// is noticed when the database is in WAL mode, as T3 Code leaves it.
fn lock_alone(conn: &Connection) -> Result<(), DoctorError> {
    let locked = conn.busy_timeout(std::time::Duration::ZERO).and_then(|()| {
        conn.execute_batch("PRAGMA main.locking_mode = EXCLUSIVE; BEGIN EXCLUSIVE; COMMIT;")
    });
    locked.map_err(|error| {
        if is_busy(&error) {
            DoctorError::InUse
        } else {
            DoctorError::Store(error.into())
        }
    })
}

/// Rewrites the database, which gives the free space back and turns automatic
/// shrinking on. A rewrite that does not finish leaves the database as it was.
pub fn compact(state: &StateDir) -> Result<(), DoctorError> {
    let database = state.database();
    if !database.exists() {
        return Err(DoctorError::Missing);
    }
    let _owner = OwnerLock::acquire(state).map_err(|error| match error {
        Error::ServerAlreadyRunning(_) => DoctorError::InUse,
        other => DoctorError::Store(other),
    })?;
    connection::check_database_file(&database).map_err(DoctorError::Store)?;
    let conn = open(&database, OpenFlags::SQLITE_OPEN_READ_WRITE).map_err(DoctorError::Store)?;
    lock_alone(&conn)?;
    reclaim::room_for(&conn).map_err(DoctorError::Room)?;
    conn.execute_batch("PRAGMA synchronous = NORMAL; PRAGMA checkpoint_fullfsync = ON;")
        .and_then(|()| reclaim::rewrite(&conn, "VACUUM"))
        .map_err(|error| DoctorError::Compact(error.into()))
}

/// Reads the whole current database: what the old one is about to be deleted
/// for has to be readable.
fn check_current(conn: &Connection) -> Result<(), DoctorError> {
    let found: Result<String, _> =
        conn.query_row("PRAGMA current_v2.quick_check(1)", [], |row| row.get(0));
    match found {
        Ok(answer) if answer == "ok" => Ok(()),
        Ok(answer) => Err(DoctorError::CurrentDamaged(answer)),
        Err(error) => Err(DoctorError::CurrentDamaged(error.to_string())),
    }
}

/// Deletes the database from before 0.1.0, unless it holds a project, thread or
/// message that the current one does not.
pub fn remove_legacy_database(state: &StateDir) -> Result<(), DoctorError> {
    let (database, legacy) = (state.database(), state.legacy_database());
    if !legacy.exists() {
        return Ok(());
    }
    // Without the current one, the old one is all there is.
    if !database.exists() {
        return Err(DoctorError::Missing);
    }
    connection::check_database_file(&database).map_err(DoctorError::Store)?;
    connection::check_database_file(&legacy).map_err(|error| match error {
        Error::Sqlite(cause) if is_busy(&cause) => DoctorError::LegacyInUse,
        other => DoctorError::Compare(other),
    })?;
    let conn = open(&legacy, OpenFlags::SQLITE_OPEN_READ_WRITE).map_err(DoctorError::Compare)?;
    lock_alone(&conn).map_err(|error| match error {
        DoctorError::InUse => DoctorError::LegacyInUse,
        other => other,
    })?;
    if new_format(&conn).map_err(DoctorError::Compare)? {
        return Err(DoctorError::NewFormat);
    }
    attach(&conn, &database).map_err(DoctorError::Compare)?;
    let only = legacy_only(&conn).map_err(DoctorError::Compare)?;
    if only != LegacyOnly::default() {
        return Err(DoctorError::Unmigrated(only));
    }
    check_current(&conn)?;
    // The database before its log, which keeps the commits if this fails.
    for suffix in ["", "-wal", "-shm"] {
        let mut file = legacy.clone().into_os_string();
        file.push(suffix);
        match fs::remove_file(&file) {
            Err(error) if error.kind() != ErrorKind::NotFound => {
                return Err(DoctorError::Delete(PathBuf::from(file), error));
            }
            _ => {}
        }
    }
    Ok(())
}
