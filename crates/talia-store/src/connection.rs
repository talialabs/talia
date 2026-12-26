//! Connections set up as upstream's are: `node:sqlite`'s defaults, then the
//! pragmas of upstream's `Sqlite.ts`.

use std::path::Path;
use std::time::Duration;

use rusqlite::config::DbConfig;
use rusqlite::{Connection, OpenFlags};

use crate::backup;
use crate::error::{Error, Result, is_busy, is_damaged};
use crate::files;
use crate::migrations::{self, Applied, MigrationProgress, ahead};

pub(crate) const BUSY_TIMEOUT: Duration = Duration::from_millis(5_000);

/// PASSIVE checkpoints keep the write-ahead log at its peak size until the
/// last connection closes, so SQLite is told to cut it back.
const WAL_SIZE_LIMIT: i64 = 128 * 1024 * 1024;

/// The writer's own checkpoint threshold, in frames, when a checkpoint thread
/// does the ordinary ones.
pub(crate) const BACKSTOP_AUTOCHECKPOINT: u32 = 20_000;

/// Room for every statement a server repeats, as upstream's cache holds.
const STATEMENT_CACHE: usize = 200;

/// Opens a connection with the settings `node:sqlite` opens with, where
/// SQLite as built here differs.
pub(crate) fn open(path: &Path, flags: OpenFlags) -> rusqlite::Result<Connection> {
    let conn = Connection::open_with_flags(path, flags | OpenFlags::SQLITE_OPEN_NO_MUTEX)?;
    conn.set_db_config(DbConfig::SQLITE_DBCONFIG_DEFENSIVE, true)?;
    conn.set_db_config(DbConfig::SQLITE_DBCONFIG_DQS_DML, false)?;
    conn.set_db_config(DbConfig::SQLITE_DBCONFIG_DQS_DDL, false)?;
    conn.busy_timeout(BUSY_TIMEOUT)?;
    conn.set_prepared_statement_cache_capacity(STATEMENT_CACHE);
    Ok(conn)
}

/// Opens a database that exists and is current, to add to it beside its owner.
pub(crate) fn open_existing(path: &Path) -> Result<Connection> {
    check_database_file(path)?;
    let conn = open(path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    let latest = migrations::check(&conn)?.latest;
    if latest != migrations::HEAD {
        return Err(Error::Migration(format!(
            "The database at {} is at migration {latest}, and this talia build at {}. Use the \
             talia that runs the server, or restart the server with this one.",
            path.display(),
            migrations::HEAD
        )));
    }
    conn.pragma_update(None, "foreign_keys", "ON")?;
    conn.execute_batch("PRAGMA synchronous = NORMAL; PRAGMA checkpoint_fullfsync = ON;")?;
    Ok(conn)
}

/// Reads a database's migration history without writing to it: closing a
/// writer could checkpoint the log a crashed server left, even without a
/// single write.
pub(crate) fn check_database_file(path: &Path) -> Result<()> {
    let check = || -> Result<()> {
        let conn = open(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        migrations::check(&conn)?;
        Ok(())
    };
    match check() {
        Err(Error::Sqlite(error)) if is_busy(&error) => check(),
        other => other,
    }
    .map_err(|error| damaged(path, error))
}

fn damaged(path: &Path, error: Error) -> Error {
    match error {
        Error::Sqlite(source) if is_damaged(&source) => Error::Damaged {
            path: path.to_owned(),
            source,
        },
        other => other,
    }
}

pub(crate) struct Writer {
    pub(crate) conn: Connection,
    /// Whether the database is in WAL mode, so that others can read while it
    /// is written.
    pub(crate) wal: bool,
    pub(crate) applied: Vec<Applied>,
}

/// Opens the database for writing, creating it if it never existed, and runs
/// the pending migrations.
pub(crate) fn open_writer(
    path: &Path,
    migrate_through: u32,
    progress: &mut dyn FnMut(MigrationProgress),
    backup: Option<&mut (dyn FnMut(&str) + Send + 'static)>,
) -> Result<Writer> {
    if let Some(directory) = path.parent() {
        std::fs::create_dir_all(directory).map_err(Error::io(format!(
            "Could not create {}",
            directory.display()
        )))?;
    }
    match std::fs::canonicalize(path) {
        Err(_) => files::refuse_if_missing(path)?,
        Ok(resolved) => {
            if files::wal_path(&resolved).exists() {
                check_database_file(path)?;
            }
        }
    }
    set_up(path, migrate_through, progress, backup).map_err(|error| damaged(path, error))
}

fn set_up(
    path: &Path,
    migrate_through: u32,
    progress: &mut dyn FnMut(MigrationProgress),
    backup: Option<&mut (dyn FnMut(&str) + Send + 'static)>,
) -> Result<Writer> {
    let mut conn = open(
        path,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE,
    )?;
    // Refuse a history this build cannot continue before changing anything.
    let latest = migrations::check(&conn)?.latest;
    // A new database has nothing to go back to.
    let copies = backup.is_some();
    if let Some(tell) = backup
        && latest > 0
        && latest < migrate_through
        && let Some((first, _)) = migrations::manifest().find(|(id, _)| *id > latest)
    {
        backup::before_migration(&conn, path, first, tell)?;
    }
    conn.pragma_update(None, "foreign_keys", "ON")?;
    let tables: i64 = conn.query_row(
        "SELECT COUNT(*) FROM sqlite_schema WHERE type = 'table'",
        [],
        |row| row.get(0),
    )?;
    if tables == 0 {
        conn.execute_batch("PRAGMA auto_vacuum = INCREMENTAL")?;
    }
    let mode: String = conn.query_row("PRAGMA journal_mode = WAL", [], |row| row.get(0))?;
    conn.execute_batch("PRAGMA synchronous = NORMAL; PRAGMA checkpoint_fullfsync = ON;")?;
    conn.query_row(
        &format!("PRAGMA journal_size_limit = {WAL_SIZE_LIMIT}"),
        [],
        |_| Ok(()),
    )?;
    let mut applied = Vec::new();
    // Index builds sort the whole history; let SQLite spill to disk.
    if latest < migrate_through {
        conn.execute_batch("PRAGMA temp_store = FILE")?;
        applied = migrations::run(&mut conn, migrate_through, progress)?;
    }
    if migrate_through == migrations::HEAD && ahead::is_pending(&conn)? {
        conn.execute_batch("PRAGMA temp_store = FILE")?;
        ahead::run(&mut conn, progress)?;
    }
    // Also when nothing was left to do: the one before may have ended here.
    if copies && let Err(error) = backup::finish(path) {
        tracing::warn!(%error, "could not remove older copies of the database");
    }
    conn.execute_batch("PRAGMA temp_store = MEMORY")?;
    // Stale statistics of once small tables cause scans after they grow.
    let analyzed = conn
        .prepare("SELECT 1 FROM sqlite_schema WHERE name = 'sqlite_stat1'")?
        .exists([])?;
    if analyzed {
        conn.execute_batch("DELETE FROM sqlite_stat1; ANALYZE sqlite_schema;")?;
    }
    Ok(Writer {
        conn,
        wal: mode.eq_ignore_ascii_case("wal"),
        applied,
    })
}
