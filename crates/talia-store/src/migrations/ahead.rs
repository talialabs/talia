//! Indexes that upstream's schema at [`super::HEAD`] does not have: those of its
//! migrations after it, and one of talia's own. They have no row in the ledger.
//!
//! Only what upstream's own migrations may still run over later, and what a
//! talia that does not know it can work with: the ledger ends at `HEAD`, so a
//! version from before, put back after an update that failed, opens the
//! database as ever, and needs no copy to go back to.
//!
//! A large history takes long to read, so only a new database has them from the
//! start: any other gets them from [`Store::make_missing_indexes`] once the
//! server answers, and until then its queries do without.

use std::pin::pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use rusqlite::{
    Connection, InterruptHandle, OptionalExtension, Transaction, TransactionBehavior, params,
};
use tokio::sync::oneshot;

use crate::error::{Error, Result};
use crate::reclaim::agents_work;
use crate::store::Store;

/// Rows that are read ahead at once.
const ROWS: i64 = 10_000;

/// How long other writes may wait for an index. One that needs longer, on a
/// slow disk for one, is given up, and the database stays as it was.
const LONGEST: Duration = Duration::from_secs(5);
const INTERRUPTS: Duration = Duration::from_millis(50);

struct Index {
    /// The migration of upstream that makes it. None is talia's own.
    id: Option<u32>,
    name: &'static str,
    /// Upstream's statement, byte for byte, where it has one: the schema keeps it.
    sql: &'static str,
    /// The last row of its table.
    last: &'static str,
    /// Reads what `sql` and the dropping of the index before it do of the rows
    /// after the first number, up to the second.
    read: &'static str,
}

/// What migration 185 drops. The search within a thread of a talia before
/// 0.1.0-rehearsal.40 names it and fails without it, so it goes at the first
/// start that finds all of [`INDEXES`] made: whoever comes from such a version
/// can go back to it until talia starts once more.
const DROPPED: &str = "idx_orch_events_stream_sequence";

/// Its next rows after those three values, and the last of them.
const READ_DROPPED: &str = "SELECT aggregate_kind, stream_id, sequence FROM (
    SELECT aggregate_kind, stream_id, sequence FROM orchestration_events
      INDEXED BY idx_orch_events_stream_sequence
    WHERE (aggregate_kind, stream_id, sequence) > (?1, ?2, ?3)
    ORDER BY aggregate_kind, stream_id, sequence LIMIT ?4)
  ORDER BY aggregate_kind DESC, stream_id DESC, sequence DESC LIMIT 1";

/// The first two are of upstream's 18a057ef4 and 46297a77e.
const INDEXES: [Index; 3] = [
    Index {
        id: Some(185),
        name: "idx_orch_events_command_id",
        sql: "CREATE INDEX idx_orch_events_command_id
    ON orchestration_events(command_id)
    WHERE command_id IS NOT NULL
  ",
        last: "SELECT IFNULL(MAX(sequence), 0) FROM orchestration_events",
        // Of the index before it nearly all entries are of no command.
        read: "SELECT
      (SELECT COUNT(command_id) FROM orchestration_events NOT INDEXED
        WHERE sequence > ?1 AND sequence <= ?2),
      (SELECT COUNT(*) FROM orchestration_events
        WHERE command_id IS NULL AND sequence > ?1 AND sequence <= ?2)",
    },
    Index {
        id: Some(186),
        name: "orchestration_v2_projection_messages_resuming_idx",
        sql: "CREATE INDEX orchestration_v2_projection_messages_resuming_idx
    ON orchestration_v2_projection_messages(thread_id, updated_at DESC, message_id DESC)
    WHERE role = 'user' AND CASE WHEN json_valid(payload_json) THEN
    json_extract(payload_json, '$.createdBy') = 'user'
    OR (json_extract(payload_json, '$.createdBy') = 'agent'
      AND json_extract(payload_json, '$.creationSource') = 'mcp')
  END
  ",
        last: "SELECT IFNULL(MAX(rowid), 0) FROM orchestration_v2_projection_messages",
        read: "SELECT COUNT(json_valid(payload_json))
    FROM orchestration_v2_projection_messages NOT INDEXED
    WHERE rowid > ?1 AND rowid <= ?2 AND role = 'user'",
    },
    // For the archive, which counts the messages of all its threads: without it
    // the row of each message is read, all over the file.
    Index {
        id: None,
        name: "talia_messages_counted_idx",
        sql: "CREATE INDEX talia_messages_counted_idx
    ON orchestration_v2_projection_messages(thread_id)
    WHERE streaming = 0 AND role IN ('user', 'assistant')",
        last: "SELECT IFNULL(MAX(rowid), 0) FROM orchestration_v2_projection_messages",
        read: "SELECT COUNT(thread_id)
    FROM orchestration_v2_projection_messages NOT INDEXED
    WHERE rowid > ?1 AND rowid <= ?2 AND streaming = 0 AND role IN ('user', 'assistant')",
    },
];

// At a pin that has these migrations they run by themselves: take them out here.
const _: () = {
    let mut at = 0;
    while at < INDEXES.len() {
        if let Some(id) = INDEXES[at].id {
            assert!(id > super::HEAD);
        }
        at += 1;
    }
};

impl Index {
    fn is_there(&self, conn: &Connection) -> rusqlite::Result<bool> {
        let sql: Option<String> = conn
            .prepare_cached("SELECT sql FROM sqlite_schema WHERE type = 'index' AND name = ?1")?
            .query_row([self.name], |row| row.get(0))
            .optional()?;
        Ok(sql.is_some_and(|sql| sql == self.sql))
    }

    /// Not committed yet: a stop in the middle leaves what was there. SQLite
    /// cannot be interrupted while it drops an index, so whether to go on is
    /// asked after that.
    fn build<'a>(
        &self,
        conn: &'a Connection,
        goes_on: impl FnOnce() -> bool,
    ) -> rusqlite::Result<Option<Transaction<'a>>> {
        let tx = Transaction::new_unchecked(conn, TransactionBehavior::Immediate)?;
        tx.execute_batch(&format!("DROP INDEX IF EXISTS {}", self.name))?;
        if !goes_on() {
            return Ok(None);
        }
        tx.execute_batch(self.sql)?;
        Ok(Some(tx))
    }

    /// Makes it on the writer's connection, or changes nothing.
    async fn make_within(&'static self, store: &Store, longest: Duration) -> Result<Made> {
        // There while the index is built. It is used and taken out under its
        // lock, so it cannot interrupt the write that comes next.
        let building: Arc<Mutex<Option<InterruptHandle>>> = Arc::default();
        let too_slow = Arc::new(AtomicBool::new(false));
        let (begin, begun) = oneshot::channel();
        let mut made = pin!(store.exclusive({
            let (building, too_slow) = (Arc::clone(&building), Arc::clone(&too_slow));
            move |conn| {
                // One may have begun while the rows were read.
                if agents_work(conn)? {
                    return Ok(Made::NotNow);
                }
                // The command ids are sorted, which must not be in memory.
                conn.execute_batch("PRAGMA temp_store = FILE")?;
                *slot(&building) = Some(conn.get_interrupt_handle());
                let _ = begin.send(());
                let built = self.build(conn, || !too_slow.load(Ordering::SeqCst));
                slot(&building).take();
                let made = if too_slow.load(Ordering::SeqCst) {
                    drop(built);
                    Ok(Made::TooSlow)
                } else {
                    built
                        .and_then(|tx| tx.map_or(Ok(()), Transaction::commit))
                        .map(|()| Made::Yes)
                };
                // The writer keeps temporary tables in memory otherwise.
                conn.execute_batch("PRAGMA temp_store = MEMORY")?;
                Ok::<_, Error>(made?)
            }
        }));
        // The writes before it do not count.
        let _ = begun.await;
        if let Ok(made) = tokio::time::timeout(longest, &mut made).await {
            return made;
        }
        too_slow.store(true, Ordering::SeqCst);
        // Again and again: one between two statements stops neither.
        loop {
            if let Some(handle) = &*slot(&building) {
                handle.interrupt();
            }
            if let Ok(made) = tokio::time::timeout(INTERRUPTS, &mut made).await {
                return made;
            }
        }
    }
}

enum Made {
    Yes,
    /// An agent works.
    NotNow,
    TooSlow,
}

fn slot(
    building: &Mutex<Option<InterruptHandle>>,
) -> std::sync::MutexGuard<'_, Option<InterruptHandle>> {
    building.lock().unwrap_or_else(PoisonError::into_inner)
}

fn drop_old(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(&format!("DROP INDEX IF EXISTS {DROPPED}"))
}

fn has_old(conn: &Connection) -> rusqlite::Result<bool> {
    conn.prepare_cached("SELECT 1 FROM sqlite_schema WHERE type = 'index' AND name = ?1")?
        .exists([DROPPED])
}

/// For a database without rows.
pub(crate) fn make_all(conn: &Connection) -> rusqlite::Result<()> {
    drop_old(conn)?;
    INDEXES
        .iter()
        .try_for_each(|index| match index.build(conn, || true)? {
            Some(tx) => tx.commit(),
            None => Ok(()),
        })
}

fn missing(conn: &Connection) -> rusqlite::Result<Vec<&'static Index>> {
    let mut missing = Vec::new();
    for index in &INDEXES {
        if !index.is_there(conn)? {
            missing.push(index);
        }
    }
    Ok(missing)
}

impl Store {
    /// Makes the indexes that this version has and the database lacks, or, when
    /// it lacks none, drops the one that they replace. Says no, and does
    /// nothing, while an agent works: ask again later then.
    ///
    /// SQLite makes an index in one step that other writes wait for. What it
    /// has to read is read before, beside the writer and in short pieces, so
    /// that they do not wait for the disk too.
    ///
    /// Each index only saves time. Where one cannot be made, on a full disk for
    /// one, or not in five seconds, the database stays as it was and the next
    /// start tries again.
    pub async fn make_missing_indexes(&self) -> Result<bool> {
        self.make_missing_indexes_within(LONGEST).await
    }

    async fn make_missing_indexes_within(&self, longest: Duration) -> Result<bool> {
        let (missing, has_old, busy) = self
            .read(|conn| Ok::<_, Error>((missing(conn)?, has_old(conn)?, agents_work(conn)?)))
            .await?;
        if busy && (has_old || !missing.is_empty()) {
            return Ok(false);
        }
        if missing.is_empty() && has_old {
            return self.drop_old_index().await;
        }
        for index in missing {
            let last: i64 = self
                .read(move |conn| Ok::<_, Error>(conn.query_row(index.last, [], |row| row.get(0))?))
                .await?;
            for from in (0..last).step_by(ROWS as usize) {
                let rows = [from, from.saturating_add(ROWS)];
                self.read(move |conn| {
                    let mut read = conn.prepare_cached(index.read)?;
                    Ok::<_, Error>(read.query_row(rows, |_| Ok(()))?)
                })
                .await?;
            }
            match index.make_within(self, longest).await {
                Ok(Made::Yes) => {
                    tracing::info!(index = index.name, "made an index of the database")
                }
                Ok(Made::NotNow) => return Ok(false),
                Ok(Made::TooSlow) => {
                    tracing::warn!(
                        index = index.name,
                        "making an index of the database takes too long"
                    );
                    // The others wait for the next start too: asked again, this
                    // one would hold the writes up once more.
                    return Ok(true);
                }
                Err(error) => {
                    tracing::warn!(%error, index = index.name, "could not make an index of the database");
                }
            }
        }
        Ok(true)
    }

    /// SQLite reads all of an index to drop it, and cannot be interrupted then:
    /// so it is read before, as above.
    async fn drop_old_index(&self) -> Result<bool> {
        let mut last = (String::new(), String::new(), 0_i64);
        loop {
            let (kind, stream, sequence) = last;
            let next = self.read(move |conn| {
                conn.prepare_cached(READ_DROPPED)?
                    .query_row(params![kind, stream, sequence, ROWS], |row| {
                        Ok((row.get(0)?, row.get(1)?, row.get(2)?))
                    })
                    .optional()
                    .map_err(Error::from)
            });
            match next.await? {
                Some(next) => last = next,
                None => break,
            }
        }
        let dropped = self
            .exclusive(|conn| {
                if agents_work(conn)? {
                    return Ok(false);
                }
                drop_old(conn)?;
                Ok::<_, Error>(true)
            })
            .await?;
        if dropped {
            tracing::info!(index = DROPPED, "dropped an index that nothing needs");
        }
        Ok(dropped)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Options, StateDir};

    #[tokio::test]
    async fn one_that_takes_too_long_is_given_up() {
        let directory = tempfile::TempDir::new().unwrap();
        let store = Store::open(Options::new(StateDir::new(directory.path())))
            .await
            .unwrap();
        store
            .exclusive(|conn| {
                Ok::<_, Error>(conn.execute_batch(
                    "DROP INDEX idx_orch_events_command_id;
                     CREATE INDEX idx_orch_events_command_id ON orchestration_events(command_id);
                     WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 200000)
                     INSERT INTO orchestration_events (event_id, aggregate_kind, stream_id,
                       stream_version, event_type, occurred_at, command_id, actor_kind,
                       payload_json, metadata_json, application_event_version)
                     SELECT 'e' || i, 'thread', 't', i, 'x', 'x', 'c' || i, 'server', '{}', '{}', 2
                     FROM n;",
                )?)
            })
            .await
            .unwrap();
        let names = |conn: &Connection| {
            let missing = missing(conn)?;
            Ok::<_, Error>(missing.iter().map(|index| index.name).collect::<Vec<_>>())
        };
        // Nobody asks again before the next start.
        let done = store.make_missing_indexes_within(Duration::ZERO).await;
        assert!(done.unwrap());
        assert_eq!(store.read(names).await.unwrap(), [INDEXES[0].name]);
        // The old one is whole, and the next write is not interrupted.
        let found: i64 = store
            .exclusive(|conn| {
                conn.execute("UPDATE orchestration_events SET actor_kind = 'client'", [])?;
                let sql = "SELECT COUNT(*) FROM orchestration_events
                    INDEXED BY idx_orch_events_command_id WHERE command_id > ''";
                Ok::<_, Error>(conn.query_row(sql, [], |row| row.get(0))?)
            })
            .await
            .unwrap();
        assert_eq!(found, 200_000);

        assert!(store.make_missing_indexes().await.unwrap());
        assert!(store.read(names).await.unwrap().is_empty());
        store.close().await;
    }
}
