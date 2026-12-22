//! The database that is copied. Its app may be running and writing, so it is
//! only ever read, by SQLite, and in a way that leaves no file beside it.

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::{Duration, SystemTime};

use talia_store::rusqlite::backup::{Backup, StepResult};
use talia_store::rusqlite::config::DbConfig;
use talia_store::rusqlite::{Connection, Error as Sqlite, ErrorCode, OpenFlags, ffi};
use talia_store::{HEAD, StateDir};

use crate::error::{Error, Result, file};
use crate::{Progress, megabytes};

/// The first database the import takes. Upstream's app is at least there, and
/// `talia-store` upgrades from here as upstream does.
pub const OLDEST: u32 = 164;

const BUSY: Duration = Duration::from_secs(10);

/// How often a copy says how far it is.
const TELL: Duration = Duration::from_secs(5);

pub(crate) struct Source {
    home: PathBuf,
    state: StateDir,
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
        if state.database().is_file() {
            return Ok(Self { home, state });
        }
        if state.legacy_database().is_file() {
            return Err(Error::TooOld {
                home,
                found: "of the first generation".to_owned(),
                oldest: OLDEST,
                newest: HEAD,
            });
        }
        Err(none())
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
        let database = self.state.database();
        let size = |path: PathBuf| fs::metadata(path).map_or(0, |found| found.len());
        size(beside(&database, "-wal")) + size(database)
    }

    fn look(&self) -> Result<Look> {
        let database = self.state.database();
        let found = fs::metadata(&database).map_err(file("read", &database))?;
        Ok(Look {
            bytes: found.len(),
            modified: found.modified().ok(),
        })
    }

    /// With a write-ahead log the readers of a running server share its memory
    /// file. Without one nobody has the database open: `immutable` then keeps
    /// SQLite from creating those two files.
    fn open(&self, in_use: bool) -> Result<Connection> {
        let database = self.state.database();
        let how = if in_use {
            // Neither the read marks in that file are touched.
            "mode=ro&readonly_shm=1"
        } else {
            "mode=ro&immutable=1"
        };
        let uri = format!("file:{}?{how}", escaped(&database));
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

    /// Whether this talia can continue the database; its migration.
    fn check(&self, conn: &Connection) -> Result<u32> {
        let home = self.home.clone();
        let latest: Option<u32> = conn
            .query_row(
                "SELECT MAX(migration_id) FROM effect_sql_migrations",
                [],
                |row| row.get(0),
            )
            .map_err(|error| Error::NotADatabase(self.state.database(), error.to_string()))?;
        let found = latest.unwrap_or(0);
        if found < OLDEST {
            return Err(Error::TooOld {
                home,
                found: found.to_string(),
                oldest: OLDEST,
                newest: HEAD,
            });
        }
        if found > HEAD {
            return Err(Error::TooNew {
                home,
                found,
                oldest: OLDEST,
                newest: HEAD,
            });
        }
        talia_store::check(conn)?;
        Ok(found)
    }

    /// Refuses what [`copy`](Self::copy) would refuse, before anything is made.
    pub fn migration(&self) -> Result<u32> {
        let in_use = self.is_in_use();
        self.check(&self.open(in_use)?)
    }

    fn is_in_use(&self) -> bool {
        beside(&self.state.database(), "-wal").exists()
    }

    /// Copies one state of the database to `target` and returns its migration.
    pub fn copy(&self, target: &Path, progress: &Progress) -> Result<u32> {
        const TRIES: usize = 3;
        for _ in 0..TRIES {
            let in_use = self.is_in_use();
            let before = self.look()?;
            let conn = self.open(in_use)?;
            let migration = self.check(&conn)?;
            let total = self.database_bytes();
            let copied = telling(target, total, TELL, progress, || back_up(&conn, target));
            let copied = copied.map_err(|source| Error::Copy {
                path: self.state.database(),
                source,
            });
            if in_use {
                copied?;
                return Ok(migration);
            }
            // `immutable` promises SQLite that nobody writes. Had the app been
            // started meanwhile, the copy could mix two states.
            if !self.is_in_use() && self.look()? == before {
                copied?;
                return Ok(migration);
            }
            fs::remove_file(target).map_err(file("remove", target))?;
        }
        Err(Error::Changed(self.state.database()))
    }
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
