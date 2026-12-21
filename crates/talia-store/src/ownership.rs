//! The lock that keeps two servers from writing one database: an exclusive
//! SQLite transaction on `server-owner.sqlite`, shared with upstream's server.

use std::fs::{self, OpenOptions};
use std::io::ErrorKind;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::{Connection, OpenFlags};

use crate::connection;
use crate::error::{Error, Result, is_busy};
use crate::files::StateDir;

/// How often a server should ask [`OwnerLock::is_current`], as upstream does.
pub const OWNER_WATCH_INTERVAL: Duration = Duration::from_secs(5);

/// A connecting launcher probes the lock for a moment; this waits it out.
const ACQUIRE_TIMEOUT: Duration = Duration::from_millis(250);

const MACHINES_DIR: &str = "server-owner-machines";

/// The file the lock was taken on, for [`OwnerWatch::is_current`].
#[derive(Debug, Clone)]
pub(crate) struct OwnerWatch {
    path: PathBuf,
    identity: (u64, u64),
}

impl OwnerWatch {
    /// Whether that file is still the lock file. When it is not, another
    /// server can take ownership and this one must stop.
    pub(crate) fn is_current(&self) -> bool {
        match identity(&self.path) {
            Ok(identity) => identity == self.identity,
            Err(error) => !matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory),
        }
    }
}

/// Ownership of a state directory, held until dropped.
#[derive(Debug)]
pub struct OwnerLock {
    watch: OwnerWatch,
    machine: Option<Connection>,
    // Declared last: the owner lock is released after the machine's claim.
    _lock: Connection,
}

fn identity(path: &Path) -> std::io::Result<(u64, u64)> {
    fs::metadata(path).map(|metadata| (metadata.dev(), metadata.ino()))
}

impl OwnerLock {
    pub fn acquire(state: &StateDir) -> Result<OwnerLock> {
        let path = state.owner_lock();
        let failed = || format!("Could not acquire server ownership of {}", path.display());
        fs::create_dir_all(state.path()).map_err(Error::io(failed()))?;
        // Only when it is missing: closing any other descriptor of a lock this
        // process holds would drop SQLite's POSIX locks.
        if !path.exists() {
            OpenOptions::new()
                .append(true)
                .create(true)
                .mode(0o644)
                .open(&path)
                .map_err(Error::io(failed()))?;
        }
        let before = identity(&path).map_err(Error::io(failed()))?;
        let lock = connection::open(&path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        lock.busy_timeout(ACQUIRE_TIMEOUT)?;
        lock.execute_batch("BEGIN EXCLUSIVE").map_err(|error| {
            if is_busy(&error) {
                Error::ServerAlreadyRunning(state.path().to_owned())
            } else {
                Error::Sqlite(error)
            }
        })?;
        let after = identity(&path).map_err(Error::io(failed()))?;
        if before != after {
            return Err(Error::LockReplaced(path));
        }
        Ok(OwnerLock {
            watch: OwnerWatch {
                path,
                identity: after,
            },
            machine: None,
            _lock: lock,
        })
    }

    /// Whether the file this lock is held on is still the lock file. When it
    /// is not, another server can take ownership and this one must stop.
    pub fn is_current(&self) -> bool {
        self.watch.is_current()
    }

    pub(crate) fn watch(&self) -> OwnerWatch {
        self.watch.clone()
    }

    /// Records which machine holds the lock, for a home that several machines
    /// share. Failure only means a launcher on another machine waits.
    pub fn claim_machine(&mut self, hostname: &str) {
        let Some(machine) = local_machine_id() else {
            return;
        };
        self.machine = claim(
            &self.watch.path.with_file_name(MACHINES_DIR),
            &machine,
            hostname,
        )
        .ok();
    }
}

/// Whether some process holds the ownership lock, without taking it.
pub fn is_owner_lock_held(state: &StateDir) -> Result<bool> {
    let path = state.owner_lock();
    if !path.exists() {
        return Ok(false);
    }
    let conn = connection::open(&path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    conn.busy_timeout(Duration::ZERO)?;
    match conn.query_row("SELECT COUNT(*) FROM sqlite_schema", [], |_| Ok(())) {
        Ok(()) => Ok(false),
        Err(error) if is_busy(&error) => Ok(true),
        Err(error) => Err(error.into()),
    }
}

/// This boot and PID namespace, where a PID and a loopback port mean anything.
fn local_machine_id() -> Option<String> {
    let boot = fs::read_to_string("/proc/sys/kernel/random/boot_id").ok()?;
    let namespace = fs::read_link("/proc/self/ns/pid").ok()?;
    Some(
        format!("{}-{}", boot.trim(), namespace.display())
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
            .collect(),
    )
}

/// Call only while holding the owner lock: every other entry then belongs to a
/// server that is gone.
fn claim(directory: &Path, machine: &str, hostname: &str) -> Result<Connection> {
    let mut host: String = hostname
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '.' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .take(64)
        .collect();
    if host.is_empty() {
        host.push_str("unknown");
    }
    let name = format!("{machine}@{host}.sqlite");
    let failed = || format!("Could not claim {}", directory.display());
    fs::create_dir_all(directory).map_err(Error::io(failed()))?;
    for entry in fs::read_dir(directory).map_err(Error::io(failed()))? {
        let entry = entry.map_err(Error::io(failed()))?;
        if entry.file_name() != name.as_str() {
            match fs::remove_file(entry.path()) {
                Err(error) if error.kind() != ErrorKind::NotFound => {
                    return Err(Error::io(failed())(error));
                }
                _ => {}
            }
        }
    }
    let conn = connection::open(
        &directory.join(name),
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE,
    )?;
    conn.busy_timeout(ACQUIRE_TIMEOUT)?;
    conn.execute_batch("BEGIN EXCLUSIVE")?;
    Ok(conn)
}
