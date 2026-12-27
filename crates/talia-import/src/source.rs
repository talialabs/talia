//! The databases that are copied. Their app may be running and writing, so they
//! are only ever read, in a way that leaves no file beside them: by SQLite, or by
//! the file system while SQLite holds a lock.

use std::ffi::OsString;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::{Duration, SystemTime};

use talia_store::rusqlite::backup::{Backup, StepResult};
use talia_store::rusqlite::config::DbConfig;
use talia_store::rusqlite::{Connection, Error as Sqlite, ErrorCode, OpenFlags, ffi};
use talia_store::{HEAD, StateDir};

use crate::error::{Error, Result, file};
use crate::newer::{self, Unfit};
use crate::{Progress, megabytes};

const BUSY: Duration = Duration::from_secs(10);

/// How often a copy says how far it is.
const TELL: Duration = Duration::from_secs(5);

pub(crate) struct Source {
    home: PathBuf,
    state: StateDir,
    /// `statev2.sqlite`, or the first generation's `state.sqlite` where there
    /// is none yet: upstream copies that one and upgrades the copy.
    database: PathBuf,
    first_generation: bool,
}

/// How a copy of the database is made.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum How {
    /// It shares the blocks of the database, and takes only what is changed in
    /// it.
    Shared,
    /// Written anew: what the database holds, without its free pages.
    Anew,
    /// Page by page, as it is.
    Pages,
}

impl How {
    /// Another way, for a database with which this one does not work.
    pub fn next(self) -> Option<Self> {
        match self {
            Self::Shared => Some(Self::Anew),
            Self::Anew => Some(Self::Pages),
            Self::Pages => None,
        }
    }
}

/// What the space an import needs depends on.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Before {
    pub migration: u32,
    /// The bytes of the pages that hold something.
    pub live_bytes: u64,
    /// Only writing it anew gives its free pages back.
    pub keeps_free_pages: bool,
    /// What the event logs say. A talia in use does not get them.
    pub logs: u64,
    /// The tool calls in T3 Code's old format, which an upgrade drops.
    pub dropped: u64,
    /// The messages: indexes for the search are made of them, and new records of
    /// those in the old format.
    pub messages: u64,
    /// Whether the messages have all such indexes.
    pub is_searchable: bool,
    /// The most that the tool calls of one thread hold.
    pub largest_thread: u64,
}

/// What a column holds, by the lengths: what is that long is not read. Nothing
/// where there is no such column.
fn held(conn: &Connection, table: &str, column: &str) -> Result<u64, Sqlite> {
    let has = "SELECT EXISTS (SELECT 1 FROM pragma_table_info(?1) WHERE name = ?2)";
    if !conn.query_row(has, [table, column], |row| row.get(0))? {
        return Ok(0);
    }
    let sql = format!("SELECT coalesce(sum(octet_length({column})), 0) FROM {table}");
    let bytes: i64 = conn.query_row(&sql, [], |row| row.get(0))?;
    Ok(u64::try_from(bytes).unwrap_or_default())
}

/// Threads of the first generation come without their tool calls, and are small.
fn largest_thread(conn: &Connection) -> Result<u64, Sqlite> {
    const TABLE: &str = "orchestration_v2_projection_turn_items";
    if !has_table(conn, TABLE)? {
        return Ok(0);
    }
    let bytes: i64 = conn.query_row(
        &format!(
            "SELECT coalesce(max(bytes), 0) FROM (
               SELECT sum(octet_length(payload_json)) AS bytes FROM {TABLE} GROUP BY thread_id)"
        ),
        [],
        |row| row.get(0),
    )?;
    Ok(u64::try_from(bytes).unwrap_or_default())
}

fn has_table(conn: &Connection, table: &str) -> Result<bool, Sqlite> {
    let has = "SELECT EXISTS (SELECT 1 FROM sqlite_schema WHERE type = 'table' AND name = ?1)";
    conn.query_row(has, [table], |row| row.get(0))
}

/// How the file looked, to see whether somebody wrote it meanwhile.
#[derive(PartialEq)]
struct Look {
    bytes: u64,
    modified: Option<SystemTime>,
}

fn beside(database: &Path, suffix: &str) -> PathBuf {
    let mut name = OsString::from(database);
    name.push(suffix);
    name.into()
}

impl Source {
    pub fn find(home: &Path) -> Result<Self> {
        let none = || Error::NoSource(home.to_owned());
        let home = fs::canonicalize(home).map_err(|_| none())?;
        let state = StateDir::new(home.join("userdata"));
        let first_generation = !state.database().is_file();
        let database = if !first_generation {
            state.database()
        } else {
            // The older file is only what there is when the newer one never was.
            talia_store::refuse_if_missing(&state.database())?;
            state.legacy_database()
        };
        if !database.is_file() {
            return Err(none());
        }
        // SQLite keeps the log beside the file that a link leads to.
        let database = fs::canonicalize(&database).map_err(file("find", &database))?;
        Ok(Self {
            home,
            state,
            database,
            first_generation,
        })
    }

    /// The threads of `state.sqlite` where `statev2.sqlite` is what is copied:
    /// an older app may have gone on with it. Empty where there is only one.
    pub fn older_threads(&self) -> Result<Vec<String>> {
        let older = self.state.legacy_database();
        if self.first_generation || !older.is_file() {
            return Ok(Vec::new());
        }
        let database = fs::canonicalize(&older).map_err(file("find", &older))?;
        let conn = open(&database, is_in_use(&database))?;
        let ids = || -> Result<Vec<String>, Sqlite> {
            let mut statement = conn.prepare(
                "SELECT CAST(thread_id AS TEXT) FROM projection_threads WHERE deleted_at IS NULL",
            )?;
            let ids = statement.query_map([], |row| row.get(0))?;
            ids.collect()
        };
        ids().map_err(|source| Error::Copy {
            path: database,
            source,
        })
    }

    /// The first column of a statement; `first` is the one for a database of
    /// the first generation, which has other tables.
    pub fn texts(&self, sql: &str, first: &str) -> Result<Vec<String>> {
        let sql = if self.first_generation { first } else { sql };
        self.read(|conn| {
            let mut statement = conn.prepare(sql)?;
            let rows = statement.query_map([], |row| row.get(0))?;
            rows.collect()
        })
    }

    /// Reads the database where it is.
    pub fn read<T>(&self, work: impl FnOnce(&Connection) -> Result<T, Sqlite>) -> Result<T> {
        let conn = open(&self.database, is_in_use(&self.database))?;
        work(&conn).map_err(|source| Error::Copy {
            path: self.database.clone(),
            source,
        })
    }

    pub fn database(&self) -> &Path {
        &self.database
    }

    /// Links resolved.
    pub fn home(&self) -> &Path {
        &self.home
    }

    pub fn state(&self) -> &Path {
        self.state.path()
    }

    /// The database with its write-ahead log.
    pub fn database_bytes(&self) -> u64 {
        let size = |path: PathBuf| fs::metadata(path).map_or(0, |found| found.len());
        size(beside(&self.database, "-wal")) + size(self.database.clone())
    }

    /// `changed` as the error of this source.
    pub fn too_new(&self, found: u32, unfit: Unfit) -> Error {
        match unfit {
            Unfit::Store(error) => error.into(),
            Unfit::Changed(changed) => Error::TooNew {
                home: self.home.clone(),
                found,
                newest: HEAD,
                changed,
            },
        }
    }

    /// Whether this talia can continue the database; its migration. One that is
    /// newer has to be brought back to what talia knows ([`newer::fit`]).
    fn check(&self, conn: &Connection) -> Result<u32> {
        let latest: Option<u32> = conn
            .query_row(
                "SELECT MAX(migration_id) FROM effect_sql_migrations",
                [],
                |row| row.get(0),
            )
            .map_err(|source| match is_of_the_database(&source) {
                true => Error::NotADatabase(self.database.clone(), source.to_string()),
                false => Error::Copy {
                    path: self.database.clone(),
                    source,
                },
            })?;
        let found = latest.unwrap_or(0);
        if found > HEAD {
            newer::check(conn).map_err(|unfit| self.too_new(found, unfit))?;
            return Ok(found);
        }
        talia_store::check(conn)?;
        Ok(found)
    }

    /// Refuses what [`copy`](Self::copy) would refuse, before anything is made.
    pub fn before(&self) -> Result<Before> {
        let database = &self.database;
        let conn = open(database, is_in_use(database))?;
        let migration = self.check(&conn)?;
        let pragma = |name: &str| {
            conn.query_row(&format!("PRAGMA {name}"), [], |row| row.get::<_, i64>(0))
                .map(|found| u64::try_from(found).unwrap_or_default())
                .map_err(|source| Error::Copy {
                    path: database.clone(),
                    source,
                })
        };
        let failed = |source| Error::Copy {
            path: database.clone(),
            source,
        };
        let held = |table: &str, column: &str| held(&conn, table, column).map_err(failed);
        let messages = match self.first_generation {
            true => held("projection_thread_messages", "text")?,
            false => held("orchestration_v2_projection_messages", "payload_json")?,
        };
        let pages = pragma("page_count")?.saturating_sub(pragma("freelist_count")?);
        Ok(Before {
            migration,
            live_bytes: pages.saturating_mul(pragma("page_size")?),
            keeps_free_pages: pragma("auto_vacuum")? == 0,
            logs: held("orchestration_events", "payload_json")?
                + held("orchestration_v2_events", "payload_json")?,
            dropped: held("projection_thread_activities", "payload_json")?,
            messages,
            is_searchable: has_table(&conn, "orchestration_v2_message_cjk_search")
                .map_err(failed)?,
            largest_thread: largest_thread(&conn).map_err(failed)?,
        })
    }

    /// The size of the write-ahead log.
    pub fn log_bytes(&self) -> u64 {
        fs::metadata(beside(&self.database, "-wal")).map_or(0, |found| found.len())
    }

    /// Copies one state of the database to `target`, a file that is not there,
    /// and returns its migration. None: it cannot be done this way, and nothing
    /// is left of the try.
    pub fn copy(&self, how: How, target: &Path, progress: &Progress) -> Result<Option<u32>> {
        let check = |conn: &Connection| self.check(conn);
        let made = match how {
            How::Shared => {
                let work = |conn: &Connection| share(conn, &self.database, target);
                copy_database(&self.database, target, check, work)
            }
            How::Anew => {
                let total = self.before()?.live_bytes;
                let work = |conn: &Connection| {
                    let write = || talia_store::write_into(conn, target);
                    telling(target, total, TELL, progress, write)
                };
                copy_database(&self.database, target, check, work)
            }
            How::Pages => {
                let total = self.database_bytes();
                let work = |conn: &Connection| {
                    telling(target, total, TELL, progress, || back_up(conn, target))
                };
                copy_database(&self.database, target, check, work).map(|((), found)| (true, found))
            }
        };
        match made {
            // What was copied can be newer than what was looked at. This also
            // brings the log that was copied beside it into the file.
            Ok((true, found)) => match how {
                How::Pages => return Ok(Some(found)),
                How::Shared | How::Anew => {
                    let conn = Connection::open(target).map_err(|source| Error::Copy {
                        path: target.to_owned(),
                        source,
                    })?;
                    let found = self.check(&conn)?;
                    drop(conn);
                    let written = fs::File::open(target).and_then(|file| file.sync_all());
                    written.map_err(file("write", target))?;
                    return Ok(Some(found));
                }
            },
            Ok((false, _)) => {}
            Err(Error::Copy { source, .. }) if how == How::Anew && is_of_the_database(&source) => {
                tracing::warn!(%source, "the database cannot be written anew");
            }
            Err(error) => return Err(error),
        }
        remove(target)?;
        Ok(None)
    }
}

/// Whether what is in the database is why it could not be read whole, not a
/// disk or a lock: its pages can be copied all the same.
fn is_of_the_database(error: &Sqlite) -> bool {
    let code = error.sqlite_error_code();
    let of_others = [
        ErrorCode::DiskFull,
        ErrorCode::SystemIoFailure,
        ErrorCode::DatabaseBusy,
        ErrorCode::DatabaseLocked,
        ErrorCode::CannotOpen,
        ErrorCode::PermissionDenied,
        ErrorCode::OutOfMemory,
        ErrorCode::OperationInterrupted,
    ];
    !code.is_some_and(|code| of_others.contains(&code))
}

/// Removes a copy with its log.
fn remove(target: &Path) -> Result<()> {
    for suffix in ["", "-wal", "-shm", "-journal"] {
        let path = beside(target, suffix);
        match fs::remove_file(&path) {
            Err(error) if error.kind() != ErrorKind::NotFound => {
                return Err(file("remove", &path)(error));
            }
            _ => {}
        }
    }
    Ok(())
}

fn look(database: &Path) -> Result<Look> {
    let found = fs::metadata(database).map_err(file("read", database))?;
    Ok(Look {
        bytes: found.len(),
        modified: found.modified().ok(),
    })
}

/// Whether somebody may have the database open: it has a write-ahead log, or the
/// journal of a change that is under way.
fn is_in_use(database: &Path) -> bool {
    let journal = fs::metadata(beside(database, "-journal"));
    beside(database, "-wal").exists() || journal.is_ok_and(|found| found.len() > 0)
}

/// With a write-ahead log the readers of a running server share its memory
/// file. When nobody has the database open, `immutable` keeps SQLite from
/// creating those two files.
fn open(database: &Path, in_use: bool) -> Result<Connection> {
    let how = if in_use {
        // Neither the read marks in that file are touched.
        "mode=ro&readonly_shm=1"
    } else {
        "mode=ro&immutable=1"
    };
    let uri = format!("file:{}?{how}", escaped(database));
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY
        | OpenFlags::SQLITE_OPEN_URI
        | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let opened = Connection::open_with_flags(uri, flags).and_then(|conn| {
        // The last connection to close would remove the log.
        conn.set_db_config(DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE, true)?;
        conn.busy_timeout(BUSY)?;
        conn.query_row("SELECT COUNT(*) FROM sqlite_schema", [], |_| Ok(()))?;
        Ok(conn)
    });
    let database = database.to_owned();
    opened.map_err(|source| match source.sqlite_error_code() {
        Some(ErrorCode::ReadOnly | ErrorCode::CannotOpen) if in_use => {
            Error::NeedsRecovery(database)
        }
        Some(ErrorCode::NotADatabase | ErrorCode::DatabaseCorrupt) => {
            Error::NotADatabase(database, source.to_string())
        }
        _ => Error::Copy {
            path: database,
            source,
        },
    })
}

/// Copies one state of `database` to `target` with `work`, and returns its answer
/// and what `check` finds in it.
fn copy_database<T, W>(
    database: &Path,
    target: &Path,
    check: impl Fn(&Connection) -> Result<T>,
    work: impl Fn(&Connection) -> Result<W, Sqlite>,
) -> Result<(W, T)> {
    const TRIES: usize = 3;
    for _ in 0..TRIES {
        let in_use = is_in_use(database);
        let before = look(database)?;
        let conn = open(database, in_use)?;
        let checked = check(&conn)?;
        let copied = work(&conn).map_err(|source| Error::Copy {
            path: database.to_owned(),
            source,
        });
        if in_use {
            return Ok((copied?, checked));
        }
        // `immutable` promises SQLite that nobody writes. Had the app been
        // started meanwhile, the copy could mix two states.
        if !is_in_use(database) && look(database)? == before {
            return Ok((copied?, checked));
        }
        remove(target)?;
    }
    Err(Error::Changed(database.to_owned()))
}

/// Copies one state of a database that belongs to an agent.
pub(crate) fn copy_agent_database(database: &Path, target: &Path) -> Result<()> {
    let copied = copy_database(database, target, |_| Ok(()), |conn| back_up(conn, target));
    copied.map(|_| ())
}

/// Does `work`, which fills `target`, and says every so often how full it is.
/// SQLite tells nothing during a backup in one step, but the file grows with it.
fn telling<T>(
    target: &Path,
    total: u64,
    every: Duration,
    progress: &Progress,
    work: impl FnOnce() -> T,
) -> T {
    thread::scope(|scope| {
        let (working, ended) = mpsc::channel::<()>();
        scope.spawn(move || {
            while ended.recv_timeout(every) == Err(RecvTimeoutError::Timeout) {
                let copied = fs::metadata(target).map_or(0, |found| found.len());
                progress(&how_far(copied, total));
            }
        });
        let done = work();
        drop(working);
        done
    })
}

fn how_far(copied: u64, total: u64) -> String {
    // The copy can end up larger than the source was when it began.
    let copied = copied.min(total);
    let percent = (copied * 100).checked_div(total).unwrap_or(0);
    let (copied, total) = (megabytes(copied), megabytes(total));
    format!("Copied {copied} of {total} ({percent}%)")
}

/// All pages in one step: that is one read transaction, which holds up no
/// writer. In several steps every write in between would start it over.
fn back_up(from: &Connection, target: &Path) -> Result<(), Sqlite> {
    let mut to = Connection::open(target)?;
    let backup = Backup::new(from, &mut to)?;
    // It has waited for a lock as long as the connection may.
    match backup.step(-1)? {
        StepResult::Done => Ok(()),
        _ => Err(Sqlite::SqliteFailure(
            ffi::Error::new(ffi::SQLITE_BUSY),
            Some("it stayed locked by another program".to_owned()),
        )),
    }
}

/// Copies the database by sharing its blocks, and its log after it. Answers
/// whether the file system could. `conn` holds a read lock meanwhile, and with
/// that the two are one state, though the app goes on writing:
///
/// - The app appends to its log, and never begins it anew while somebody reads
///   from it. So the log of the second moment has every page that a checkpoint
///   may have moved into the file before the first, also one that was half
///   written then: SQLite takes the pages of the log first.
/// - Where all of the log is in the file already, a reader reads the file alone.
///   Then no checkpoint writes to the file while the lock is held, and a log that
///   begins anew goes on from just this file.
/// - A log that is copied while it grows ends at its last whole transaction, by
///   its checksums.
/// - Without a log, a reader's lock keeps every writer out of the file.
fn share(conn: &Connection, database: &Path, target: &Path) -> Result<bool, Sqlite> {
    conn.execute_batch("BEGIN")?;
    // The lock is taken by the first read.
    conn.query_row("SELECT COUNT(*) FROM sqlite_schema", [], |_| Ok(()))?;
    let (log, copy) = (beside(database, "-wal"), beside(target, "-wal"));
    let shared = talia_store::share_blocks(database, target)
        && (!log.exists() || talia_store::share_blocks(&log, &copy));
    conn.execute_batch("ROLLBACK")?;
    Ok(shared)
}

/// A path in an SQLite URI.
fn escaped(path: &Path) -> String {
    use std::os::unix::ffi::OsStrExt as _;
    let mut out = String::new();
    for byte in path.as_os_str().as_bytes() {
        match byte {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'/' | b'.' | b'-' | b'_' | b'~' => {
                out.push(char::from(*byte));
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a test that cannot go on fails")]
mod tests {
    use super::*;

    const MB: u64 = 1024 * 1024;

    #[test]
    fn a_copy_says_how_far_it_is_until_it_ends() {
        let folder = tempfile::tempdir().unwrap();
        let target = folder.path().join("copy");
        let (tell, told) = mpsc::channel();
        let progress: Progress = Box::new(move |what| tell.send(what.to_owned()).unwrap());
        let every = Duration::from_millis(1);
        let done = telling(&target, 4 * MB, every, &progress, || {
            // Nothing there yet.
            assert_eq!(told.recv().unwrap(), "Copied 0 MB of 4 MB (0%)");
            fs::write(&target, vec![0; 3 * 1024 * 1024]).unwrap();
            // What was said while the file was written may name less.
            told.iter()
                .find(|what| what == "Copied 3 MB of 4 MB (75%)")
                .unwrap();
            "done"
        });
        assert_eq!(done, "done");
        // Nobody speaks any more: the thread has ended, and only this holds the sender.
        drop(progress);
        assert!(told.iter().all(|what| what == "Copied 3 MB of 4 MB (75%)"));
    }

    #[test]
    fn a_copy_never_says_more_than_all() {
        assert_eq!(how_far(5 * MB, 4 * MB), "Copied 4 MB of 4 MB (100%)");
        assert_eq!(how_far(0, 0), "Copied 0 MB of 0 MB (0%)");
    }
}
