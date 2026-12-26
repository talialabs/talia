//! The purge of deleted threads' content: the effect `thread-content.purge` and
//! the sweep for what it could not take yet
//! (`ProjectionMaintenance.ts:72-92, 478-718`).
//!
//! What stays of a thread is its row, as a tombstone named "Deleted thread", the
//! two events that say it was made and deleted, and the records that storage
//! cleanup and usage history read.

use std::sync::Arc;

use async_trait::async_trait;
use talia_kernel::{Cause, DeletedContent, EffectError, EffectHandler, Env, PendingEffect, cause};
use talia_model::ThreadId;
use talia_store::rusqlite::{Connection, params};
use tokio_util::sync::CancellationToken;

use crate::Log;
use crate::error::Failure;
use crate::maintain::{Pace, Report};
use crate::steps::{DELETED_STEPS, EXPIRED_OUTPUT};

/// Titles default to the first message, so a tombstone cannot keep the real one.
const DELETED_TITLE: &str = "Deleted thread";
const BATCH: usize = 50;

/// Every table by thread that holds conversation text.
const CONTENT_TABLES: [&str; 11] = [
    "orchestration_v2_turn_item_positions",
    "orchestration_v2_projection_turn_items",
    "orchestration_v2_projection_messages",
    "orchestration_v2_projection_nodes",
    "orchestration_v2_projection_runs",
    "orchestration_v2_projection_subagents",
    "orchestration_v2_projection_context_handoffs",
    "orchestration_v2_projection_runtime_requests",
    "orchestration_v2_projection_plans",
    "mcp_app_model_context",
    // A legacy thread's transcript source.
    "projection_thread_messages",
];

/// Events a purged thread keeps besides the last one. One read of a payload that
/// is no JSON fails the whole statement, and with it the purge of every thread
/// after it; only `CASE` is sure to look first (upstream 8af222f42).
const KEPT_EVENTS: &str = "event_type IN ('thread.created', 'thread.deleted')
  OR (event_type = 'run.updated' AND (CASE WHEN json_valid(payload_json)
    THEN json_extract(payload_json, '$.status') END) IS 'running')";

/// `?1` is the thread; each statement commits on its own, and a thread that an
/// import brought back in between is left alone.
const STILL_DELETED: &str = "EXISTS (SELECT 1 FROM orchestration_v2_projection_threads
  WHERE thread_id = ?1 AND deleted_at IS NOT NULL)";

const TOMBSTONE: &str = "(SELECT json_remove(json_set(payload_json, '$.title', 'Deleted thread'),
  '$.guestShare') FROM orchestration_v2_projection_threads WHERE thread_id = ?1)";

/// The thread whose history `fork` shows. A damaged row no longer names it, but
/// the transfer that made the fork does. Upstream asks that only of the deleted
/// forks in between; of a live one it would delete what the fork still shows.
const FORK_SOURCE: &str = "CASE WHEN json_valid(fork.payload_json)
  THEN CASE WHEN json_extract(fork.payload_json, '$.forkedFrom.type') = 'run'
    THEN json_extract(fork.payload_json, '$.forkedFrom.threadId') END
  ELSE (SELECT transfer.source_thread_id
    FROM orchestration_v2_projection_context_transfers AS transfer
    WHERE transfer.type = 'fork' AND transfer.target_thread_id = fork.thread_id) END";

/// The threads whose history a live run fork, or a fork of it, still shows, or
/// that a waiting merge-back still reads: `shown(thread_id)`, for a recursive
/// `WITH`.
pub(crate) fn shown_threads() -> String {
    format!(
        "shown(thread_id) AS (
            SELECT {FORK_SOURCE}
            FROM orchestration_v2_projection_threads AS fork WHERE fork.deleted_at IS NULL
            UNION
            SELECT transfer.source_thread_id
            FROM orchestration_v2_projection_context_transfers AS transfer
            JOIN orchestration_v2_projection_threads AS target
              ON target.thread_id = transfer.target_thread_id
            WHERE transfer.type = 'merge_back' AND transfer.status = 'pending'
              AND target.deleted_at IS NULL
            UNION
            SELECT {FORK_SOURCE}
            FROM shown
            JOIN orchestration_v2_projection_threads AS fork ON fork.thread_id = shown.thread_id
          )"
    )
}

/// `purgeableThreads`: the deleted threads whose content nothing still reads.
/// With a thread, that one and the deleted sources it may have been the last to
/// show; without, every one that has something left.
fn purgeable(conn: &Connection, only: Option<&str>) -> Result<Vec<String>, Failure> {
    let candidates = match only {
        None => "SELECT thread_id FROM orchestration_v2_projection_threads
              WHERE deleted_at IS NOT NULL"
            .to_owned(),
        Some(_) => "SELECT ?1
              UNION
              SELECT CASE WHEN json_valid(fork.payload_json)
                THEN json_extract(fork.payload_json, '$.forkedFrom.threadId') END
              FROM candidate
              JOIN orchestration_v2_projection_threads AS fork
                ON fork.thread_id = candidate.thread_id
              WHERE (CASE WHEN json_valid(fork.payload_json)
                THEN json_extract(fork.payload_json, '$.forkedFrom.type') END) = 'run'"
            .to_owned(),
    };
    // A delete's own purge always runs; the sweep only takes threads with
    // something left.
    let left = match only {
        Some(_) => "1 = 1".to_owned(),
        None => left_over(),
    };
    let sql = format!(
        "WITH RECURSIVE {shown},
          candidate(thread_id) AS ({candidates})
          SELECT thread.thread_id
          FROM candidate
          JOIN orchestration_v2_projection_threads AS thread
            ON thread.thread_id = candidate.thread_id
          WHERE thread.deleted_at IS NOT NULL
            -- A damaged row has no tombstone to leave, so its thread stays as it is.
            AND json_valid(thread.payload_json)
            AND thread.thread_id NOT IN (SELECT thread_id FROM shown WHERE thread_id IS NOT NULL)
            -- Earlier effects still read the thread; a later purge or sweep takes it.
            AND NOT EXISTS (
              SELECT 1 FROM orchestration_v2_effect_outbox AS effect
              WHERE effect.thread_id = thread.thread_id
                AND effect.status IN ('pending', 'running')
                AND effect.effect_type NOT IN ('thread-content.purge', 'thread-title.generate')
            )
            -- A live parent settles its delegated task from this child's runs.
            AND NOT EXISTS (
              SELECT 1 FROM orchestration_v2_projection_subagents AS task
              JOIN orchestration_v2_projection_threads AS parent
                ON parent.thread_id = task.thread_id
              WHERE task.child_thread_id = thread.thread_id
                AND task.status IN ('idle', 'pending', 'running', 'waiting')
                AND parent.deleted_at IS NULL
            )
            AND {left}",
        shown = shown_threads()
    );
    let mut statement = conn.prepare(&sql)?;
    let id = |row: &talia_store::rusqlite::Row<'_>| row.get::<_, String>(0);
    let rows = match only {
        Some(thread) => statement.query_map(params![thread], id)?,
        None => statement.query_map(params![], id)?,
    };
    Ok(rows.collect::<Result<_, _>>()?)
}

/// Whether a purge would still change anything of `thread`.
fn left_over() -> String {
    let stream = "FROM orchestration_events
          INDEXED BY idx_orchestration_events_agent_stream_sequence
        WHERE application_event_version = 2
          AND aggregate_kind = 'thread'
          AND stream_id = thread.thread_id";
    let tables: String = CONTENT_TABLES
        .iter()
        .map(|table| {
            format!(" OR EXISTS (SELECT 1 FROM {table} WHERE thread_id = thread.thread_id)")
        })
        .collect();
    format!(
        "(thread.title <> '{DELETED_TITLE}'
          -- A thread renamed to the placeholder still has its first title in thread.created.
          OR EXISTS (SELECT 1 {stream}
            AND event_type IN ('thread.created', 'thread.deleted')
            AND CASE WHEN json_valid(payload_json)
              THEN json_extract(payload_json, '$.title') IS NOT '{DELETED_TITLE}' END)
          OR (CASE WHEN json_valid(thread.payload_json)
            THEN json_type(thread.payload_json, '$.guestShare') END) IS NOT NULL
          -- An interrupted pass leaves events the purge does not keep.
          OR EXISTS (SELECT 1 {stream}
            AND NOT ({KEPT_EVENTS}))
          OR EXISTS (SELECT 1 FROM orchestration_v2_effect_outbox AS effect
            WHERE effect.thread_id = thread.thread_id
              AND effect.effect_type <> 'thread-content.purge'
              AND (effect.status IN ('succeeded', 'cancelled')
                OR (effect.status = 'failed' AND effect.last_error IS NOT NULL)))
          {tables})"
    )
}

impl Log {
    /// Removes the content of deleted threads: of `thread` and the sources it
    /// released, or of every deleted thread. Returns the rows removed.
    pub async fn purge_deleted(&self, thread: Option<&ThreadId>) -> Result<u64, PurgeError> {
        let only = thread.map(ThreadId::as_str).map(str::to_owned);
        let report = &mut Report::new(Env::clone(self.0.env.get()));
        self.purge(only, &mut Pace::none(), report)
            .await
            .map_err(PurgeError)
    }

    /// With no thread, `prune.rs` calls it: what a fork still showed, what failed,
    /// and what an import brought along deleted.
    pub(crate) async fn purge(
        &self,
        only: Option<String>,
        pace: &mut Pace,
        report: &mut Report,
    ) -> Result<u64, Failure> {
        let store = self.store();
        let sweep = only.is_none();
        let threads = store
            .read(move |conn| purgeable(conn, only.as_deref()))
            .await?;
        let now = self.0.now().to_string();
        let mut purged = 0;
        // A thread that was just deleted is not news; what a sweep finds is.
        report.walk("deleted threads");
        if sweep && !threads.is_empty() {
            report.deletes();
        }
        let of = i64::try_from(threads.len()).unwrap_or(i64::MAX);
        for (done, thread) in (0..).zip(threads) {
            let thread: Arc<str> = thread.into();
            let run = |sql: String| {
                let thread = Arc::clone(&thread);
                store.write(move |tx| -> Result<usize, Failure> {
                    Ok(tx.execute(&sql, params![&*thread])?)
                })
            };
            pace.write(|| {
                run(format!(
                    "UPDATE orchestration_events
                SET payload_json = json_remove(
                  json_set(payload_json, '$.title', '{DELETED_TITLE}'), '$.guestShare')
                WHERE application_event_version = 2 AND aggregate_kind = 'thread'
                  AND stream_id = ?1
                  AND event_type IN ('thread.created', 'thread.deleted')
                  AND json_valid(payload_json)
                  AND {STILL_DELETED}"
                ))
            })
            .await?;
            // The last row holds the stream's position, so any other one becomes
            // the tombstone. Before the deletes, so that it never borrows a
            // prompt from a row already gone.
            pace.write(|| {
                run(format!(
                "UPDATE orchestration_events
                SET event_type = 'thread.deleted', payload_json = {TOMBSTONE}, metadata_json = '{{}}'
                WHERE sequence = (SELECT MAX(sequence) FROM orchestration_events
                    WHERE application_event_version = 2 AND aggregate_kind = 'thread'
                      AND stream_id = ?1)
                  AND NOT ({KEPT_EVENTS})
                  AND {STILL_DELETED}"
                ))
            })
            .await?;
            // In batches, so that a huge thread never holds the writer for long.
            for table in CONTENT_TABLES {
                let batch = format!(
                    "DELETE FROM {table}
                    WHERE rowid IN (SELECT rowid FROM {table} WHERE thread_id = ?1 LIMIT {BATCH})
                      AND {STILL_DELETED}"
                );
                loop {
                    let removed = pace.write(|| run(batch.clone())).await?;
                    purged += removed as u64;
                    report.so_far(done, of, purged);
                    pace.rest().await;
                    if removed < BATCH {
                        break;
                    }
                }
            }
            // Newest first: a row borrowing its prompt goes before the one it
            // borrows from.
            let events = format!(
                "DELETE FROM orchestration_events
                WHERE sequence IN (
                    SELECT sequence FROM orchestration_events
                      INDEXED BY idx_orchestration_events_agent_stream_sequence
                    WHERE application_event_version = 2 AND aggregate_kind = 'thread'
                      AND stream_id = ?1
                      AND NOT ({KEPT_EVENTS})
                      AND sequence < (SELECT MAX(sequence) FROM orchestration_events
                        WHERE application_event_version = 2 AND aggregate_kind = 'thread'
                          AND stream_id = ?1)
                    ORDER BY sequence DESC
                    LIMIT {BATCH})
                  AND {STILL_DELETED}"
            );
            loop {
                let removed = pace.write(|| run(events.clone())).await?;
                purged += removed as u64;
                report.so_far(done, of, purged);
                pace.rest().await;
                if removed < BATCH {
                    break;
                }
            }
            // Settled requests can hold answers and titles. A failed one stays
            // as the mark that keeps a deleted thread's worktree; its text goes.
            pace.write(|| {
                run(format!(
                    "DELETE FROM orchestration_v2_effect_outbox
                WHERE thread_id = ?1 AND status IN ('succeeded', 'cancelled')
                  AND {STILL_DELETED}"
                ))
            })
            .await?;
            pace.write(|| {
                run(format!(
                    "UPDATE orchestration_v2_effect_outbox
                SET payload_json = CASE
                    WHEN NOT json_valid(payload_json) THEN payload_json
                    WHEN json_type(payload_json, '$.title') = 'text'
                      THEN json_set(payload_json, '$.title', '{DELETED_TITLE}')
                    ELSE json_remove(payload_json, '$.feedback', '$.answers')
                  END,
                  last_error = NULL
                WHERE thread_id = ?1 AND status = 'failed' AND {STILL_DELETED}"
                ))
            })
            .await?;
            // No import refills it.
            let (id, at) = (Arc::clone(&thread), now.clone());
            pace.write(|| {
                store.write(move |tx| -> Result<usize, Failure> {
                    let sql = format!(
                        "UPDATE orchestration_v2_legacy_imports SET transcript_imported_at = ?2
                        WHERE thread_id = ?1 AND transcript_imported_at IS NULL
                          AND {STILL_DELETED}"
                    );
                    Ok(tx.execute(&sql, params![&*id, at])?)
                })
            })
            .await?;
            pace.write(|| {
                run(format!(
                    "DELETE FROM orchestration_v2_projection_metadata
                WHERE projection_name IN ('{EXPIRED_OUTPUT}' || ?1, '{DELETED_STEPS}' || ?1)
                  AND {STILL_DELETED}"
                ))
            })
            .await?;
            // Last, because the new title is what marks the purge as done.
            pace.write(|| {
                run(format!(
                    "UPDATE projection_threads SET title = '{DELETED_TITLE}'
                WHERE thread_id = ?1 AND {STILL_DELETED}"
                ))
            })
            .await?;
            pace.write(|| {
                run(format!(
                    "UPDATE orchestration_v2_projection_threads
                SET title = '{DELETED_TITLE}', payload_json = {TOMBSTONE}
                WHERE thread_id = ?1 AND deleted_at IS NOT NULL"
                ))
            })
            .await?;
            pace.rest().await;
        }
        report.end(purged);
        Ok(purged)
    }
}

/// Deleted threads' content could not be removed.
#[derive(Debug, thiserror::Error)]
#[error("could not purge deleted threads")]
pub struct PurgeError(#[source] Failure);

#[async_trait]
impl DeletedContent for Log {
    async fn purge_deleted_thread(&self, thread_id: &ThreadId) -> Result<(), Cause> {
        self.purge_deleted(Some(thread_id))
            .await
            .map(|_| ())
            .map_err(|error| Arc::new(error) as Cause)
    }
}

/// Handles `thread-content.purge`.
pub(crate) struct Purge(pub Log);

#[async_trait]
impl EffectHandler for Purge {
    async fn execute(
        &self,
        effect: &PendingEffect,
        _will_retry: bool,
        _cancelled: CancellationToken,
    ) -> Result<(), EffectError> {
        let purged = self.0.purge_deleted(Some(&effect.thread_id)).await;
        purged.map(drop).map_err(|error| EffectError {
            message: error.to_string(),
            retry: true,
            cause: Some(cause(error)),
        })
    }
}
