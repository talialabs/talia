//! The deletion of old tool calls (`StepRetention.ts`, upstream 82b9c8121 with
//! 3d573831ac, 89559876e0, 1e209ff71 and 8af222f42, all after the pin). Only
//! where the setting `deleteOldToolCalls` is on, which it is not by itself.
//!
//! Two rules. The tool calls and the reasoning of a thread nobody touched for 30
//! days go, of a subagent's after 2 days: its answer is stored in the thread that
//! asked. And 2 days after a compaction the long input and output of the calls
//! before it go, while the calls stay.
//!
//! Upstream has a third, for the nodes that repeat a finished call. It is not
//! here: every reader of nodes would have to make them up again.
//!
//! What a thread shows changes without an event.

use std::fmt::Write as _;
use std::sync::Arc;

use talia_contracts::stored;
use talia_kernel::Env;
use talia_model::{Timestamp, TurnItem};
use talia_store::WriteTx;
use talia_store::rusqlite::{OptionalExtension, params};
pub(crate) use talia_timeline::DELETED_STEPS;

use crate::Log;
use crate::error::Failure;
use crate::maintain::{Pace, Report};
use crate::purge::shown_threads;

const DAY: i64 = 24 * 60 * 60 * 1000;
const SUBAGENT_IDLE: i64 = 2 * DAY;
const THREAD_IDLE: i64 = 30 * DAY;
/// Agents still look up output from just before a compaction for some hours.
const COMPACTED: i64 = 2 * DAY;

const THREADS: usize = 500;
/// Bounds how long one write holds the others up.
const BATCH: usize = 50;
/// Each of these rows can hold megabytes.
const OUTPUTS: usize = 10;
/// Smaller rows save less than the write costs.
const MIN_BYTES: i64 = 4 * 1024;
const SCHEMA_VERSION: i64 = 2;

/// Below this, in bytes that are in use, old tool calls cost too little.
const MIN_DATABASE: i64 = 1024 * 1024 * 1024;

/// `DEFERRED_WORK_ITEM_TYPES`: what a timeline folds away.
const STEPS: &str = "('command_execution', 'reasoning', 'file_change', 'file_search', \
                     'web_search', 'dynamic_tool')";

/// Of the columns of a turn item: finished, not failed, and not shown inline.
/// The recording that a `preview_recording_stop` names is freed with its thread,
/// so that call stays. So does a row whose JSON is damaged.
const UNREAD: &str = "status IN ('completed', 'interrupted', 'cancelled')
  AND inline_work_output = 0
  AND NOT (type = 'dynamic_tool' AND CASE WHEN json_valid(payload_json)
    THEN COALESCE(json_extract(payload_json, '$.toolName'), '') LIKE '%preview_recording_stop'
    ELSE 1 END)";

/// Names the row that holds the newest compaction whose earlier output is gone.
pub(crate) const EXPIRED_OUTPUT: &str = "expired-output:";

/// What one pass deleted.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Steps {
    /// Tool calls and reasoning.
    pub deleted: u64,
    /// Tool calls that lost their long input and output.
    pub shortened: u64,
}

/// `thread` is a side chat, whose steps say what it touched when files are
/// restored; or a live fork or a merge that waits still reads it. A thread
/// whose row is damaged may be either.
fn protected() -> String {
    format!(
        "(CASE WHEN json_valid(thread.payload_json)
            THEN json_extract(thread.payload_json, '$.lineage.sideChat') IS 1 ELSE 1 END
          OR thread.thread_id IN (
            WITH RECURSIVE {shown}
            SELECT thread_id FROM shown WHERE thread_id IS NOT NULL))",
        shown = shown_threads()
    )
}

/// `thread` is at work. A provider's own subagent works in turns without a run.
const WORKING: &str = "(
  EXISTS (
    SELECT 1 FROM orchestration_v2_projection_runs AS run
    WHERE run.thread_id = thread.thread_id
      AND run.status IN ('preparing', 'queued', 'starting', 'running', 'waiting'))
  OR EXISTS (
    SELECT 1 FROM orchestration_v2_projection_nodes AS root
      INDEXED BY orchestration_v2_projection_nodes_live_idx
    WHERE root.thread_id = thread.thread_id AND root.kind = 'root_turn' AND root.run_id IS NULL
      AND root.status IN ('pending', 'starting', 'running', 'waiting')))";

/// A compaction before `?1`, unless its run was taken back.
const OLD_COMPACTION: &str = "compaction.type = 'compaction' AND compaction.status = 'completed'
  AND compaction.updated_at <= ?1
  AND NOT EXISTS (
    SELECT 1 FROM orchestration_v2_projection_runs AS run
    WHERE run.run_id = compaction.run_id AND run.status = 'rolled_back')";

/// `item` ended before such a compaction of its own conversation: a scheduled
/// task or another provider compacts only what is its own, and a command can
/// begin before a compaction and print its result after it.
fn compacted_past() -> String {
    format!(
        "EXISTS (
          SELECT 1 FROM orchestration_v2_projection_turn_items AS compaction
            INDEXED BY orchestration_v2_projection_turn_items_thread_type_idx
          WHERE compaction.thread_id = item.thread_id AND {OLD_COMPACTION}
            AND compaction.provider_thread_id IS item.provider_thread_id
            AND compaction.ordinal > item.ordinal
            AND compaction.updated_at >= item.updated_at)"
    )
}

struct IdleThread {
    row: i64,
    id: String,
    updated_at: String,
    idle: bool,
}

/// The next steps of a thread that is still as idle as it was. Returns how many
/// went.
fn delete_steps(
    tx: &WriteTx<'_>,
    thread: &str,
    updated_at: &str,
    now: &str,
) -> Result<usize, Failure> {
    let sql = format!(
        "DELETE FROM orchestration_v2_projection_turn_items
        WHERE rowid IN (
          SELECT rowid FROM orchestration_v2_projection_turn_items
            INDEXED BY orchestration_v2_projection_turn_items_thread_type_idx
          WHERE thread_id = ?1 AND type IN {STEPS} AND {UNREAD}
          LIMIT {BATCH})
          AND EXISTS (
            SELECT 1 FROM orchestration_v2_projection_threads AS thread
            WHERE thread.thread_id = ?1 AND thread.updated_at = ?2 AND thread.deleted_at IS NULL
              AND NOT {protected} AND NOT {WORKING})
        RETURNING turn_item_id, node_id",
        protected = protected()
    );
    let gone = {
        let mut statement = tx.prepare_cached(&sql)?;
        let rows = statement.query_map([thread, updated_at], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?))
        })?;
        rows.collect::<Result<Vec<_>, _>>()?
    };
    let mut position = tx.prepare_cached(
        "DELETE FROM orchestration_v2_turn_item_positions
         WHERE thread_id = ?1 AND turn_item_id = ?2",
    )?;
    let mut node = tx.prepare_cached(
        "DELETE FROM orchestration_v2_projection_nodes
         WHERE node_id = ?1 AND kind IN ('tool_call', 'reasoning')",
    )?;
    for (item, of) in &gone {
        position.execute([thread, item])?;
        if let Some(of) = of {
            node.execute([of])?;
        }
    }
    if !gone.is_empty() {
        note(tx, DELETED_STEPS, thread, 0, now)?;
    }
    Ok(gone.len())
}

/// A row as it was read, and what it becomes.
struct Shortened {
    row: i64,
    before: String,
    after: String,
}

/// The payload without its long input and output; `None` for one that cannot be
/// read, which stays.
fn shortened(payload: &str) -> Option<String> {
    let item: TurnItem = talia_json::from_str(payload).ok()?;
    let item = talia_timeline::without_output(&item)?;
    stored::with(|| talia_json::to_string(&item)).ok()
}

impl Log {
    /// Whether the setting is on now. Off where nobody knows: without a reader of
    /// the settings, with settings that cannot be read, and without the key.
    fn deletes_steps(&self) -> bool {
        let settings = self.0.settings.get();
        settings.is_some_and(|settings| settings.current().delete_old_tool_calls == Some(true))
    }

    /// As [`Log::prune_steps`], in a database that is large enough for it.
    pub(crate) async fn prune_steps_of_a_large_database(
        &self,
        pace: &mut Pace,
    ) -> Result<(), Failure> {
        if !self.deletes_steps() {
            return Ok(());
        }
        let used = self.store().read(|conn| -> Result<i64, Failure> {
            let of = |name: &str| conn.query_row(&format!("PRAGMA {name}"), [], |row| row.get(0));
            let (pages, free, size): (i64, i64, i64) =
                (of("page_count")?, of("freelist_count")?, of("page_size")?);
            Ok((pages - free) * size)
        });
        if used.await? < MIN_DATABASE {
            return Ok(());
        }
        self.prune_steps_with(pace).await.map(drop)
    }

    /// Deletes old tool calls if the setting says so, however large the database
    /// is. It is asked before each write, so that turning it off stops a pass at
    /// once.
    ///
    /// # Errors
    ///
    /// The database fails. What went until then is gone.
    pub async fn prune_steps(&self) -> Result<Steps, crate::PruneError> {
        let steps = self.prune_steps_with(&mut Pace::none()).await;
        steps.map_err(crate::PruneError)
    }

    async fn prune_steps_with(&self, pace: &mut Pace) -> Result<Steps, Failure> {
        let report = &mut Report::new(Env::clone(self.0.env.get()));
        let now = self.0.now();
        Ok(Steps {
            deleted: self.delete_idle_steps(now, pace, report).await?,
            shortened: self.shorten_compacted(now, pace, report).await?,
        })
    }

    async fn delete_idle_steps(
        &self,
        now: Timestamp,
        pace: &mut Pace,
        report: &mut Report,
    ) -> Result<u64, Failure> {
        let (Some(subagents), Some(others)) =
            (before(now, SUBAGENT_IDLE), before(now, THREAD_IDLE))
        else {
            return Ok(0);
        };
        report.walk("old tool calls");
        let mut deleted = 0;
        let mut cursor = 0;
        while self.deletes_steps() {
            let (subagents, others) = (subagents.clone(), others.clone());
            let page = self.store().read(move |conn| -> Result<_, Failure> {
                let sql = format!(
                    "SELECT thread.rowid, thread.thread_id, thread.updated_at,
                      thread.deleted_at IS NULL
                        AND thread.updated_at <= CASE
                          WHEN CASE WHEN json_valid(thread.payload_json)
                            THEN json_extract(thread.payload_json,
                                '$.lineage.relationshipToParent') = 'subagent'
                              OR json_type(thread.payload_json, '$.delegatedFrom') = 'object' END
                          THEN ?2 ELSE ?3 END
                        AND NOT {protected} AND NOT {WORKING}
                        -- Most idle threads were emptied by an earlier pass.
                        AND EXISTS (
                          SELECT 1 FROM orchestration_v2_projection_turn_items
                            INDEXED BY orchestration_v2_projection_turn_items_thread_type_idx
                          WHERE thread_id = thread.thread_id AND type IN {STEPS} AND {UNREAD})
                    FROM orchestration_v2_projection_threads AS thread
                    WHERE thread.rowid > ?1
                    ORDER BY thread.rowid LIMIT {THREADS}",
                    protected = protected()
                );
                let mut statement = conn.prepare(&sql)?;
                let rows = statement.query_map(params![cursor, subagents, others], |row| {
                    Ok(IdleThread {
                        row: row.get(0)?,
                        id: row.get(1)?,
                        updated_at: row.get(2)?,
                        idle: row.get::<_, Option<bool>>(3)?.unwrap_or(false),
                    })
                })?;
                Ok(rows.collect::<Result<Vec<_>, _>>()?)
            });
            let page = page.await?;
            let last = page.last().map(|thread| thread.row);
            let full = page.len() == THREADS;
            for thread in page.into_iter().filter(|thread| thread.idle) {
                let thread = Arc::new(thread);
                loop {
                    if !self.deletes_steps() {
                        report.end(deleted);
                        return Ok(deleted);
                    }
                    report.deletes();
                    let (of, noted) = (Arc::clone(&thread), now.to_string());
                    let delete = pace.write(|| {
                        self.store()
                            .write(move |tx| delete_steps(tx, &of.id, &of.updated_at, &noted))
                    });
                    let gone = delete.await?;
                    deleted += gone as u64;
                    pace.rest().await;
                    if gone < BATCH {
                        break;
                    }
                }
            }
            match last {
                Some(row) if full => cursor = row,
                _ => break,
            }
        }
        report.end(deleted);
        Ok(deleted)
    }

    async fn shorten_compacted(
        &self,
        now: Timestamp,
        pace: &mut Pace,
        report: &mut Report,
    ) -> Result<u64, Failure> {
        let Some(cutoff) = before(now, COMPACTED).filter(|_| self.deletes_steps()) else {
            return Ok(0);
        };
        report.walk("output from before a compaction");
        let at = cutoff.clone();
        // With the last compaction of each that was done already.
        let threads = self.store().read(move |conn| -> Result<_, Failure> {
            let sql = format!(
                "SELECT * FROM (
                  SELECT thread.thread_id,
                    COALESCE((
                      SELECT last_sequence FROM orchestration_v2_projection_metadata
                      WHERE projection_name = '{EXPIRED_OUTPUT}' || thread.thread_id), -1) AS done,
                    (
                      SELECT MAX(compaction.ordinal)
                      FROM orchestration_v2_projection_turn_items AS compaction
                        INDEXED BY orchestration_v2_projection_turn_items_thread_type_idx
                      WHERE compaction.thread_id = thread.thread_id AND {OLD_COMPACTION}
                    ) AS until
                  FROM orchestration_v2_projection_threads AS thread
                  WHERE thread.deleted_at IS NULL AND NOT {protected}
                ) WHERE until > done",
                protected = protected()
            );
            let mut statement = conn.prepare(&sql)?;
            let rows = statement.query_map([at], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, i64>(2)?,
                ))
            })?;
            Ok(rows.collect::<Result<Vec<_>, _>>()?)
        });
        let mut count = 0;
        for (thread, done, until) in threads.await? {
            let thread: Arc<str> = thread.into();
            let mut cursor = done;
            loop {
                if !self.deletes_steps() {
                    report.end(count);
                    return Ok(count);
                }
                let (of, at) = (Arc::clone(&thread), cutoff.clone());
                let page = self.store().read(move |conn| -> Result<_, Failure> {
                    let sql = format!(
                        "SELECT rowid, ordinal, payload_json
                        FROM orchestration_v2_projection_turn_items AS item
                          INDEXED BY orchestration_v2_projection_turn_items_window_ordinal_idx
                        WHERE thread_id = ?2 AND ordinal > ?3 AND ordinal < ?4
                          AND inline_work_output >= 0
                          AND type IN ('command_execution', 'dynamic_tool')
                          AND octet_length(payload_json) > {MIN_BYTES} AND {UNREAD}
                          AND {past}
                        ORDER BY ordinal LIMIT {OUTPUTS}",
                        past = compacted_past()
                    );
                    let mut statement = conn.prepare_cached(&sql)?;
                    let rows = statement.query_map(params![at, &*of, cursor, until], |row| {
                        Ok((
                            row.get::<_, i64>(0)?,
                            row.get::<_, i64>(1)?,
                            row.get::<_, String>(2)?,
                        ))
                    })?;
                    Ok(rows.collect::<Result<Vec<_>, _>>()?)
                });
                let page = page.await?;
                let last = page.len() < OUTPUTS;
                cursor = match page.last() {
                    Some((_, ordinal, _)) if !last => *ordinal,
                    _ => until,
                };
                let rows = page.into_iter().filter_map(|(row, _, before)| {
                    let after = shortened(&before)?;
                    Some(Shortened { row, before, after })
                });
                let rows: Vec<Shortened> = rows.collect();
                if !rows.is_empty() {
                    if !self.deletes_steps() {
                        report.end(count);
                        return Ok(count);
                    }
                    report.deletes();
                }
                let (of, at, noted) = (Arc::clone(&thread), cutoff.clone(), now.to_string());
                let write = pace.write(|| {
                    self.store().write(move |tx| {
                        let changed = shorten(tx, &of, &at, &rows)?;
                        note(tx, EXPIRED_OUTPUT, &of, cursor, &noted)?;
                        Ok::<_, Failure>(changed)
                    })
                });
                count += write.await? as u64;
                pace.rest().await;
                if last {
                    break;
                }
            }
        }
        report.end(count);
        Ok(count)
    }
}

/// The time `age` ago, as it is stored.
fn before(now: Timestamp, age: i64) -> Option<String> {
    Timestamp::from_epoch_millis(now.epoch_millis() - age).map(|at| at.to_string())
}

/// Writes the rows that are still as they were read, in a thread that nothing
/// protects since.
fn shorten(
    tx: &WriteTx<'_>,
    thread: &str,
    cutoff: &str,
    rows: &[Shortened],
) -> Result<usize, Failure> {
    let mut sql = String::from(
        "UPDATE orchestration_v2_projection_turn_items AS item SET payload_json = ?5
        WHERE item.rowid = ?3 AND item.thread_id = ?2 AND item.payload_json = ?4",
    );
    let _ = write!(
        sql,
        " AND {past} AND EXISTS (
            SELECT 1 FROM orchestration_v2_projection_threads AS thread
            WHERE thread.thread_id = item.thread_id AND thread.deleted_at IS NULL
              AND NOT {protected})",
        past = compacted_past(),
        protected = protected()
    );
    let mut statement = tx.prepare_cached(&sql)?;
    let mut changed = 0;
    for row in rows {
        changed += statement.execute(params![cutoff, thread, row.row, row.before, row.after])?;
    }
    Ok(changed)
}

/// What is gone of the thread, and until where, unless the thread went away.
fn note(
    tx: &WriteTx<'_>,
    what: &str,
    thread: &str,
    through: i64,
    now: &str,
) -> Result<(), Failure> {
    let sql = "SELECT 1 FROM orchestration_v2_projection_threads
        WHERE thread_id = ?1 AND deleted_at IS NULL";
    let there = tx.query_row(sql, [thread], |_| Ok(())).optional()?;
    if there.is_some() {
        tx.execute(
            "INSERT INTO orchestration_v2_projection_metadata
              (projection_name, schema_version, last_sequence, updated_at)
            VALUES (?1, ?2, ?3, ?4)
            ON CONFLICT(projection_name) DO UPDATE SET
              last_sequence = excluded.last_sequence, updated_at = excluded.updated_at",
            params![format!("{what}{thread}"), SCHEMA_VERSION, through, now],
        )?;
    }
    Ok(())
}
