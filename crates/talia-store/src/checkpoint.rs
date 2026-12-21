//! Checkpoints on a second connection, as upstream's checkpoint worker does
//! them. A checkpoint copies pages into the database and syncs it; on the
//! writer's connection every write would wait for that sync.

use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use rusqlite::Connection;

/// Where checkpoint deadlines get the time from.
pub type Clock = Arc<dyn Fn() -> Instant + Send + Sync>;

/// When the checkpoint thread copies the write-ahead log back. The defaults
/// are upstream's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CheckpointPolicy {
    /// New frames that start a checkpoint.
    pub frames: i64,
    /// How long frames may wait when fewer arrive.
    pub max_age: Duration,
    /// How long after a write the thread looks, to take writes in bursts.
    pub debounce: Duration,
    /// The writer's own threshold, for when this thread falls behind.
    pub writer_backstop_frames: u32,
}

impl Default for CheckpointPolicy {
    fn default() -> Self {
        CheckpointPolicy {
            frames: 4_000,
            max_age: Duration::from_secs(30),
            debounce: Duration::from_millis(50),
            writer_backstop_frames: crate::connection::BACKSTOP_AUTOCHECKPOINT,
        }
    }
}

/// The frames in the write-ahead log and how many are already copied back.
#[derive(Debug, Clone, Copy)]
struct Wal {
    busy: bool,
    log: i64,
    checkpointed: i64,
}

pub(crate) struct Checkpointer {
    conn: Connection,
    policy: CheckpointPolicy,
    last_attempt: i64,
    deadline: Option<Instant>,
}

impl Checkpointer {
    pub(crate) fn new(conn: Connection, policy: CheckpointPolicy) -> rusqlite::Result<Self> {
        conn.execute_batch("PRAGMA checkpoint_fullfsync = ON")?;
        Ok(Checkpointer {
            conn,
            policy,
            last_attempt: 0,
            deadline: None,
        })
    }

    fn state(&self, mode: &str) -> rusqlite::Result<Wal> {
        self.conn
            .prepare_cached(&format!("PRAGMA wal_checkpoint({mode})"))?
            .query_row([], |row| {
                Ok(Wal {
                    busy: row.get::<_, i64>(0)? != 0,
                    log: row.get(1)?,
                    checkpointed: row.get(2)?,
                })
            })
    }

    /// Looks at the log and checkpoints it if enough is new, or if `force`
    /// says its deadline passed. Returns whether it checkpointed.
    fn check(&mut self, force: bool, now: Instant) -> rusqlite::Result<bool> {
        let mut wal = self.state("NOOP")?;
        // While a reader pins the log, count new frames instead of retrying on
        // every write.
        if wal.log >= 0 && wal.log < self.last_attempt {
            self.last_attempt = 0;
        }
        let added = wal.log - wal.checkpointed.max(self.last_attempt);
        let attempted = added >= self.policy.frames || (force && wal.log > wal.checkpointed);
        if attempted {
            self.last_attempt = wal.log;
            self.state("PASSIVE")?;
            wal = self.state("NOOP")?;
            if wal.log >= 0 && wal.log < self.last_attempt {
                self.last_attempt = 0;
            }
        }
        let pending = wal.busy || wal.log > wal.checkpointed;
        if force || attempted || !pending {
            self.deadline = None;
        }
        // Retry even if a reader pinned frame zero and writes have stopped.
        if pending {
            self.deadline.get_or_insert(now + self.policy.max_age);
        } else {
            self.last_attempt = 0;
        }
        Ok(attempted)
    }

    /// Serves write notices until the store drops their sender.
    pub(crate) fn run(mut self, writes: Receiver<()>, clock: Clock) {
        loop {
            let notice = match self.deadline {
                Some(deadline) => writes.recv_timeout(deadline.saturating_duration_since(clock())),
                None => writes.recv().map_err(|_| RecvTimeoutError::Disconnected),
            };
            let force = match notice {
                Ok(()) => {
                    std::thread::sleep(self.policy.debounce);
                    while writes.try_recv().is_ok() {}
                    false
                }
                Err(RecvTimeoutError::Timeout) => true,
                Err(RecvTimeoutError::Disconnected) => return,
            };
            if let Err(error) = self.check(force, clock()) {
                tracing::warn!(%error, "checkpoint failed");
                self.deadline = Some(clock() + self.policy.max_age);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checkpoints_at_the_frame_threshold_or_the_deadline() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("db.sqlite");
        let writer = Connection::open(&path).unwrap();
        writer
            .execute_batch(
                "PRAGMA journal_mode = WAL; PRAGMA wal_autocheckpoint = 0; CREATE TABLE t(x);",
            )
            .unwrap();
        let policy = CheckpointPolicy {
            frames: 5,
            ..CheckpointPolicy::default()
        };
        let mut checkpointer = Checkpointer::new(Connection::open(&path).unwrap(), policy).unwrap();
        let start = Instant::now();

        // Two frames: too few, so a deadline is set and kept.
        assert!(!checkpointer.check(false, start).unwrap());
        assert_eq!(checkpointer.deadline, Some(start + policy.max_age));
        writer.execute("INSERT INTO t VALUES (1)", []).unwrap();
        let later = start + Duration::from_secs(1);
        assert!(!checkpointer.check(false, later).unwrap());
        assert_eq!(checkpointer.deadline, Some(start + policy.max_age));

        assert!(checkpointer.check(true, later).unwrap());
        assert_eq!(checkpointer.deadline, None);
        let wal = checkpointer.state("NOOP").unwrap();
        assert_eq!(wal.log, wal.checkpointed);

        for _ in 0..5 {
            writer.execute("INSERT INTO t VALUES (2)", []).unwrap();
        }
        assert!(checkpointer.check(false, later).unwrap());
        assert_eq!(checkpointer.deadline, None);
    }
}
