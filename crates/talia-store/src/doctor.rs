//! What `talia doctor` does to a database (upstream
//! `persistence/DatabaseMaintenance.ts`): look at it, rewrite it, and delete the
//! one from before 0.1.0. The rewrite holds the owner lock, so no server runs
//! meanwhile; the removal, as upstream's, only needs the old database to itself.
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
    /// A server or another program has a database open.
    #[error("Stop the talia server before repairing the database.")]
    InUse,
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
        "The current database is missing legacy records. Projects missing: {projects}. Threads \
         missing: {threads}. Keep the old database for recovery."
    )]
    Unmigrated { projects: i64, threads: i64 },
    #[error("Could not delete the old database at {}.", .0.display())]
    Delete(PathBuf, #[source] Error),
    /// The database is newer than this build, or damaged.
    #[error(transparent)]
    Store(Error),
}

/// Records that only the database from before 0.1.0 has.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LegacyOnly {
    pub projects: i64,
    pub threads: i64,
}

#[derive(Debug, Clone, Copy)]
pub struct Inspection {
    pub size: DatabaseSize,
    /// How big the database from before 0.1.0 is, if it is there.
    pub legacy_bytes: Option<u64>,
    /// `None` when there is none, or it could not be compared.
    pub legacy_only: Option<LegacyOnly>,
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
               WHERE current.thread_id = legacy.thread_id))",
        [],
        |row| {
            Ok(LegacyOnly {
                projects: row.get(0)?,
                threads: row.get(1)?,
            })
        },
    )?)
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
    let legacy_only = legacy_bytes.and_then(|_| {
        let conn = open(&legacy, read).ok()?;
        attach(&conn, &database).ok()?;
        legacy_only(&conn).ok()
    });
    Ok(Inspection {
        size,
        legacy_bytes,
        legacy_only,
    })
}

/// Refused while any other connection has the file open, even an idle one.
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

/// Deletes the database from before 0.1.0, unless it holds a project or thread
/// that the current one does not.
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
    connection::check_database_file(&legacy).map_err(DoctorError::Store)?;
    let failed = |error: Error| DoctorError::Delete(legacy.clone(), error);
    let conn = open(&legacy, OpenFlags::SQLITE_OPEN_READ_WRITE).map_err(failed)?;
    lock_alone(&conn)?;
    attach(&conn, &database).map_err(failed)?;
    let only = legacy_only(&conn).map_err(failed)?;
    if only.projects > 0 || only.threads > 0 {
        return Err(DoctorError::Unmigrated {
            projects: only.projects,
            threads: only.threads,
        });
    }
    // The database before its log, which keeps the commits if this fails.
    for suffix in ["", "-wal", "-shm"] {
        let mut file = legacy.clone().into_os_string();
        file.push(suffix);
        match fs::remove_file(&file) {
            Err(error) if error.kind() != ErrorKind::NotFound => {
                let cause = Error::Io {
                    context: format!("Could not remove {}", Path::new(&file).display()),
                    source: error,
                };
                return Err(failed(cause));
            }
            _ => {}
        }
    }
    Ok(())
}
