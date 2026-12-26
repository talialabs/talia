//! Indexes of upstream's migrations after [`super::HEAD`] that talia has
//! already, without a row in the ledger.
//!
//! Only what upstream's own migration may still run over later, and what a
//! talia that does not know it can work with: the ledger ends at `HEAD`, so a
//! version from before, put back after an update that failed, opens the
//! database as ever, and needs no copy to go back to.

use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior};

use super::MigrationProgress;
use crate::error::Result;

struct Index {
    /// The migration of upstream that makes it.
    id: u32,
    migration: &'static str,
    name: &'static str,
    /// Upstream's statement, byte for byte: the schema keeps it.
    sql: &'static str,
}

/// Of upstream's 18a057ef4 and 46297a77e. Migration 185 also drops
/// `idx_orch_events_stream_sequence`; a talia of before December 27, 2026 names
/// it in a query, so it goes in a later version than the one that stopped.
const INDEXES: [Index; 2] = [
    Index {
        id: 185,
        migration: "FewerEventIndexWrites",
        name: "idx_orch_events_command_id",
        sql: "CREATE INDEX idx_orch_events_command_id
    ON orchestration_events(command_id)
    WHERE command_id IS NOT NULL
  ",
    },
    Index {
        id: 186,
        migration: "ResumingMessageIndex",
        name: "orchestration_v2_projection_messages_resuming_idx",
        sql: "CREATE INDEX orchestration_v2_projection_messages_resuming_idx
    ON orchestration_v2_projection_messages(thread_id, updated_at DESC, message_id DESC)
    WHERE role = 'user' AND CASE WHEN json_valid(payload_json) THEN
    json_extract(payload_json, '$.createdBy') = 'user'
    OR (json_extract(payload_json, '$.createdBy') = 'agent'
      AND json_extract(payload_json, '$.creationSource') = 'mcp')
  END
  ",
    },
];

// At a pin that has these migrations they run by themselves: take them out here.
const _: () = assert!(INDEXES[0].id > super::HEAD);

fn is_there(conn: &Connection, index: &Index) -> rusqlite::Result<bool> {
    let sql: Option<String> = conn
        .prepare_cached("SELECT sql FROM sqlite_schema WHERE type = 'index' AND name = ?1")?
        .query_row([index.name], |row| row.get(0))
        .optional()?;
    Ok(sql.is_some_and(|sql| sql == index.sql))
}

/// Whether a database at `HEAD` lacks one of them.
pub(crate) fn is_pending(conn: &Connection) -> rusqlite::Result<bool> {
    for index in &INDEXES {
        if !is_there(conn, index)? {
            return Ok(true);
        }
    }
    Ok(false)
}

fn make(conn: &mut Connection, index: &Index) -> rusqlite::Result<()> {
    let tx: Transaction<'_> = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    tx.execute_batch(&format!("DROP INDEX IF EXISTS {}", index.name))?;
    tx.execute_batch(index.sql)?;
    tx.commit()
}

/// Makes those that a database at `HEAD` lacks. Each only saves time: where one
/// cannot be made, on a full disk for one, the database stays as it was and the
/// next start tries again.
pub(crate) fn run(
    conn: &mut Connection,
    progress: &mut dyn FnMut(MigrationProgress),
) -> Result<()> {
    let mut pending = Vec::new();
    for index in &INDEXES {
        if !is_there(conn, index)? {
            pending.push(index);
        }
    }
    let total = pending.len();
    for (done, index) in pending.into_iter().enumerate() {
        progress(MigrationProgress {
            current: done + 1,
            total,
            long: true,
            id: index.id,
            name: index.migration,
        });
        match make(conn, index) {
            Ok(()) => tracing::info!(index = index.name, "made an index of the database"),
            Err(error) => {
                tracing::warn!(%error, index = index.name, "could not make an index of the database");
            }
        }
    }
    Ok(())
}
