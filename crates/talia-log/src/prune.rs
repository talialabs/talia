//! What the log deletes of threads that stay: events and receipts nothing reads
//! any more (`ProjectionMaintenance.ts`, lines given at each condition) and
//! effects that ended (`EffectOutbox.ts:999-1036`).
//!
//! - The conditions are upstream's, in its words. In addition a row stays when
//!   its JSON or its date cannot be read, where upstream's pass fails.
//! - Every statement that deletes says itself which rows it may take, also when
//!   what chose the rows was wrong.
//! - Each step commits on its own. A pass that a restart or a crash cut short is
//!   done again from its start by the next one, since the mark moves only at
//!   the end. What was deleted is not there to be walked again; what a pass
//!   kept is, since it may go by now.

use std::collections::HashSet;

use talia_kernel::Env;
use talia_model::Timestamp;
use talia_store::WriteTx;
use talia_store::rusqlite::{Connection, OptionalExtension, params};

use crate::Log;
use crate::error::Failure;
use crate::maintain::{Pace, Report};

const DAY: i64 = 24 * 60 * 60 * 1000;
/// Clients that come back and repeated commands read this much of the log.
const RETAINED_EVENTS: i64 = DAY;
const RETAINED_EFFECTS: i64 = 7 * DAY;
const PAGE: usize = 50;
const EFFECTS: usize = 500;
/// Sequences read at a time, and streams.
const WINDOW: i64 = 1000;
const HEADS: usize = 500;

/// The rows of `orchestration_v2_projection_metadata`: how far events may be
/// deleted, the head of the log when the last pass ended, and the newest receipt
/// of an old thread that a pass left.
const PRUNED_THROUGH: &str = "event-log-pruned-through";
const MARK: &str = "event-log-prune-mark";
const RECEIPTS_THROUGH: &str = "legacy-receipts-through";
const SCHEMA_VERSION: i64 = 2;

/// Which events may go once they are old enough (`:211-228`).
const PRUNABLE: &str = "CASE
    WHEN event.application_event_version = 1 THEN 0
    -- An importer takes a thread without thread.created as not yet imported.
    WHEN event.event_type = 'thread.created' THEN 0
    WHEN NOT json_valid(event.payload_json) THEN 0
    -- What a run attempt started with, for the usage history.
    WHEN event.event_type = 'run.updated'
      AND json_extract(event.payload_json, '$.status') = 'running' THEN 0
    -- The newest row keeps each stream's version and the sequence of its snapshot.
    -- By its version, for which there is an index: versions grow as sequences do.
    WHEN event.stream_version = (
      SELECT MAX(newer.stream_version) FROM orchestration_events AS newer
      WHERE newer.aggregate_kind = event.aggregate_kind
        AND newer.stream_id = event.stream_id
    ) THEN 0
    ELSE 1
  END";

/// An event from before version 2 of a thread whose messages were imported
/// (`:356-373`).
const IMPORTED_EVENT: &str = "(event.application_event_version = 1
    AND event.aggregate_kind = 'thread'
    AND EXISTS (SELECT 1 FROM orchestration_v2_legacy_imports AS legacy_import
      WHERE legacy_import.thread_id = event.stream_id
        AND legacy_import.transcript_imported_at IS NOT NULL))";

/// The same for a receipt (`:390-404`). All others stay, so that a command that
/// comes twice is known however old it is.
const IMPORTED_RECEIPT: &str = "(receipt.command_type = 'legacy'
    AND receipt.aggregate_kind = 'thread'
    AND EXISTS (SELECT 1 FROM orchestration_v2_legacy_imports AS legacy_import
      WHERE legacy_import.thread_id = receipt.aggregate_id
        AND legacy_import.transcript_imported_at IS NOT NULL))";

/// The event that holds the prompt of this one, which has none of its own
/// (`:126-134`).
const BORROWED: &str = "CASE
    WHEN event.event_type IN ('subagent.updated', 'turn-item.updated')
      AND json_valid(event.payload_json)
    THEN CASE json_type(event.payload_json, '$.promptSequence')
      WHEN 'integer' THEN json_extract(event.payload_json, '$.promptSequence') END
  END";
/// The stream of an event that cannot be read, so that nobody knows which
/// prompt it borrows.
const UNCLEAR: &str = "CASE
    WHEN event.event_type IN ('subagent.updated', 'turn-item.updated')
      AND NOT json_valid(event.payload_json)
    THEN event.stream_id
  END";

/// Effects that may go (`EffectOutbox.ts:1010-1021`). `?1` is a week ago. A
/// failed one stays: it is the mark that keeps a deleted thread's worktree. The
/// continuation that an unfinished run goes on from counts the crashes before it.
const SETTLED: &str = "status IN ('succeeded', 'cancelled')
    AND completed_at < ?1
    AND julianday(completed_at) IS NOT NULL
    AND NOT (
      effect_type = 'provider-runtime.continue'
      AND EXISTS (
        SELECT 1 FROM orchestration_v2_projection_runs AS recovery_run
        WHERE recovery_run.thread_id = orchestration_v2_effect_outbox.thread_id
          AND recovery_run.status IN ('queued', 'preparing', 'starting', 'running', 'waiting')
          AND CASE
            WHEN json_valid(recovery_run.payload_json)
              AND json_valid(orchestration_v2_effect_outbox.payload_json)
            THEN json_extract(recovery_run.payload_json, '$.restartContinuationOfRunId') =
              json_extract(orchestration_v2_effect_outbox.payload_json, '$.sourceRunId')
            ELSE 1
          END
      )
    )";

/// Of each stream its last event, in descending order of the streams, with one
/// index seek each (`:145-207`). `?1`, `?2` is the stream before the first, or
/// null.
const STREAM_HEADS: &str = "WITH RECURSIVE heads(aggregate_kind, stream_id, sequence, n) AS (
    SELECT ?1, ?2, NULL, 0 WHERE ?1 IS NOT NULL
    UNION ALL
    SELECT * FROM (
      SELECT aggregate_kind, stream_id, sequence, 1 FROM orchestration_events
      WHERE ?1 IS NULL
      ORDER BY aggregate_kind DESC, stream_id DESC, stream_version DESC
      LIMIT 1
    )
    UNION ALL
    SELECT event.aggregate_kind, event.stream_id, event.sequence, heads.n + 1
    FROM heads
    JOIN orchestration_events AS event ON event.sequence = coalesce(
      (SELECT sequence FROM orchestration_events
        WHERE aggregate_kind = heads.aggregate_kind AND stream_id < heads.stream_id
        ORDER BY stream_id DESC, stream_version DESC LIMIT 1),
      (SELECT sequence FROM orchestration_events
        WHERE aggregate_kind < heads.aggregate_kind
        ORDER BY aggregate_kind DESC, stream_id DESC, stream_version DESC LIMIT 1)
    )
    WHERE heads.n < ?3
  )";

/// What a pass deleted, or would.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Pruned {
    pub events: u64,
    pub receipts: u64,
    /// Rows of deleted threads.
    pub purged: u64,
}

/// Old events and receipts could not be deleted.
#[derive(Debug, thiserror::Error)]
#[error("could not delete what the log no longer needs")]
pub struct PruneError(#[source] pub(crate) Failure);

struct Bounds {
    /// How far the read tables have the events.
    projected: i64,
    mark: Option<(i64, String)>,
    pruned_through: i64,
    receipts_through: Option<i64>,
    head: i64,
    last_receipt: i64,
    /// The first event, and the last one from before version 2: how far a walk
    /// is, is told by them.
    first: i64,
    last_old: i64,
}

impl Bounds {
    fn read(conn: &Connection) -> Result<Self, Failure> {
        let row = |name: &str| {
            conn.query_row(
                "SELECT last_sequence, updated_at FROM orchestration_v2_projection_metadata
                WHERE projection_name = ?1",
                [name],
                |row| Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?)),
            )
            .optional()
        };
        let last = |column: &str, table: &str| {
            let sql = format!("SELECT COALESCE(MAX({column}), 0) FROM {table}");
            conn.query_row(&sql, [], |row| row.get::<_, i64>(0))
        };
        Ok(Self {
            projected: row("thread-projections")?.map_or(0, |(sequence, _)| sequence),
            mark: row(MARK)?,
            pruned_through: row(PRUNED_THROUGH)?.map_or(0, |(sequence, _)| sequence),
            receipts_through: row(RECEIPTS_THROUGH)?.map(|(rowid, _)| rowid),
            head: last("sequence", "orchestration_events")?,
            last_receipt: last("rowid", "orchestration_command_receipts")?,
            first: conn.query_row(
                "SELECT COALESCE(MIN(sequence), 0) FROM orchestration_events",
                [],
                |row| row.get(0),
            )?,
            last_old: conn.query_row(
                "SELECT COALESCE(MAX(sequence), 0) FROM orchestration_events
                WHERE application_event_version = 1",
                [],
                |row| row.get(0),
            )?,
        })
    }

    /// Up to where events may go now (`:849-855`): the head that a pass left at
    /// least a day ago, as far as the read tables have it. `None` when no mark
    /// is that old, or its date cannot be read.
    fn through(&self, now: Timestamp) -> Option<i64> {
        let (mark, at) = self.mark.as_ref()?;
        let age = now.epoch_millis() - Timestamp::parse(at).ok()?.epoch_millis();
        let through = (*mark).min(self.projected).max(self.pruned_through);
        (age >= RETAINED_EVENTS).then_some(through)
    }

    /// No receipt after the ones a pass left is of an old thread (`:875-877`).
    fn receipts(&self) -> i64 {
        let through = self.receipts_through.unwrap_or(self.last_receipt);
        through.min(self.last_receipt)
    }
}

fn list(ids: &[i64]) -> Result<String, Failure> {
    Ok(serde_json::to_string(ids)?)
}

// The statements that delete take of the rows they are given only those that
// may go.

fn delete_events(tx: &WriteTx<'_>, old: &[i64], through: i64) -> Result<usize, Failure> {
    let sql = format!(
        "DELETE FROM orchestration_events AS event
        WHERE event.sequence IN (SELECT value FROM json_each(?1))
          AND event.sequence <= ?2 AND {PRUNABLE} = 1"
    );
    Ok(tx.execute(&sql, params![list(old)?, through])?)
}

fn delete_imported_events(tx: &WriteTx<'_>, old: &[i64]) -> Result<usize, Failure> {
    let sql = format!(
        "DELETE FROM orchestration_events AS event
        WHERE event.sequence IN (SELECT value FROM json_each(?1))
          AND {IMPORTED_EVENT}"
    );
    Ok(tx.execute(&sql, [list(old)?])?)
}

fn delete_imported_receipts(tx: &WriteTx<'_>, old: &[i64]) -> Result<usize, Failure> {
    let sql = format!(
        "DELETE FROM orchestration_command_receipts AS receipt
        WHERE receipt.rowid IN (SELECT value FROM json_each(?1))
          AND {IMPORTED_RECEIPT}"
    );
    Ok(tx.execute(&sql, [list(old)?])?)
}

/// What the events that stay need of older ones.
#[derive(Default)]
struct Borrowed {
    prompts: HashSet<i64>,
    /// Streams with an event that cannot be read: nobody knows what it needs.
    unclear: HashSet<String>,
}

impl Borrowed {
    fn add(&mut self, (prompt, unclear): (Option<i64>, Option<String>)) {
        self.prompts.extend(prompt);
        self.unclear.extend(unclear);
    }

    fn needs(&self, sequence: i64, stream: &str) -> bool {
        self.prompts.contains(&sequence) || self.unclear.contains(stream)
    }
}

/// Which prompts the rows after `after` borrow, and the last of these rows.
fn borrowed_since(conn: &Connection, borrowed: &mut Borrowed, after: i64) -> Result<i64, Failure> {
    let sql = format!(
        "SELECT {BORROWED}, {UNCLEAR}, event.sequence FROM orchestration_events AS event
        WHERE event.sequence > ?1"
    );
    let mut statement = conn.prepare_cached(&sql)?;
    let mut rows = statement.query([after])?;
    let mut last = after;
    while let Some(row) = rows.next()? {
        borrowed.add((row.get(0)?, row.get(1)?));
        last = last.max(row.get(2)?);
    }
    Ok(last)
}

/// Whether to delete, or only to say how much would go.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Act {
    Count,
    Delete,
}

fn announce(what: &'static str, rows: u64) {
    if rows > 0 {
        tracing::info!(what, rows, "will delete what the log no longer needs");
    }
}

/// The effects are few enough to be counted first.
fn conclude(what: &'static str, counted: u64, deleted: u64) {
    if counted == deleted {
        tracing::info!(what, rows = deleted, "deleted what the log no longer needs");
    } else {
        // Written meanwhile: a prompt that is borrowed again keeps its event.
        tracing::warn!(
            what,
            counted,
            deleted,
            "deleted another number than counted"
        );
    }
}

impl Log {
    /// One pass: the events that were in the log when a pass at least a day
    /// ago ended, then what deleted threads left, then the events and receipts
    /// of imported old threads (`pruneEventStore`, `:822-902`).
    pub async fn prune(&self) -> Result<Pruned, PruneError> {
        self.prune_with(&mut Pace::none()).await.map_err(PruneError)
    }

    /// What [`Log::prune`] would delete now, besides what is left of deleted
    /// threads. Writes nothing.
    pub async fn count_prunable(&self) -> Result<Pruned, PruneError> {
        self.count().await.map_err(PruneError)
    }

    async fn count(&self) -> Result<Pruned, Failure> {
        let (pace, report) = (&mut Pace::none(), &mut Report::none());
        let bounds = self.store().read(Bounds::read).await?;
        let mut pruned = Pruned::default();
        if let Some(through) = bounds.through(self.0.now()) {
            let borrowed = self.borrowed(through, bounds.head, pace, report).await?;
            let walk = self.prune_events(Act::Count, &bounds, through, borrowed, pace, report);
            pruned.events = walk.await?;
        }
        let imported = self.prune_imported_events(Act::Count, &bounds, pace, report);
        pruned.events += imported.await?;
        let receipts = self.prune_imported_receipts(Act::Count, &bounds, pace, report);
        (pruned.receipts, _) = receipts.await?;
        Ok(pruned)
    }

    pub(crate) async fn prune_with(&self, pace: &mut Pace) -> Result<Pruned, Failure> {
        let now = self.0.now();
        let bounds = self.store().read(Bounds::read).await?;
        let mut pruned = Pruned::default();
        let report = &mut Report::new(Env::clone(self.0.env.get()));
        let due = bounds.through(now);
        if let Some(through) = due {
            if through > bounds.pruned_through {
                // Said first, so that a client who comes back gets a snapshot
                // and never a part of what it missed.
                self.keep_number(PRUNED_THROUGH, through, now).await?;
            }
            report.walk("old events");
            let borrowed = self.borrowed(through, bounds.head, pace, report).await?;
            let walk = self.prune_events(Act::Delete, &bounds, through, borrowed, pace, report);
            pruned.events = walk.await?;
            report.end(pruned.events);
        }
        if bounds.mark.is_none() || due.is_some() {
            self.keep_number(MARK, bounds.head, now).await?;
        }
        // Before the old threads, since it marks deleted ones as imported.
        pruned.purged = self.purge(None, pace, report).await?;

        report.walk("events of imported threads");
        let walk = self.prune_imported_events(Act::Delete, &bounds, pace, report);
        let deleted = walk.await?;
        report.end(deleted);
        pruned.events += deleted;

        report.walk("receipts of imported threads");
        let walk = self.prune_imported_receipts(Act::Delete, &bounds, pace, report);
        let left;
        (pruned.receipts, left) = walk.await?;
        report.end(pruned.receipts);
        if bounds.receipts_through != Some(left) {
            self.keep_number(RECEIPTS_THROUGH, left, now).await?;
        }
        Ok(pruned)
    }

    async fn keep_number(
        &self,
        name: &'static str,
        number: i64,
        at: Timestamp,
    ) -> Result<(), Failure> {
        let write = self.store().write(move |tx| -> Result<(), Failure> {
            tx.execute(
                "INSERT INTO orchestration_v2_projection_metadata
                  (projection_name, schema_version, last_sequence, updated_at)
                VALUES (?1, ?2, ?3, ?4)
                ON CONFLICT(projection_name) DO UPDATE SET
                  last_sequence = excluded.last_sequence, updated_at = excluded.updated_at",
                params![name, SCHEMA_VERSION, number, at.to_string()],
            )?;
            Ok(())
        });
        write.await
    }

    /// The events up to `through` that only repeat what the read tables have.
    /// Returns how many.
    async fn prune_events(
        &self,
        act: Act,
        bounds: &Bounds,
        through: i64,
        mut borrowed: Borrowed,
        pace: &mut Pace,
        report: &mut Report,
    ) -> Result<u64, Failure> {
        let mut seen = bounds.head;
        // What was written while that was read, so that the first write does
        // not have all of it to read.
        if act == Act::Delete {
            let read = self.store().read(move |conn| -> Result<_, Failure> {
                let last = borrowed_since(conn, &mut borrowed, seen)?;
                Ok((borrowed, last))
            });
            (borrowed, seen) = read.await?;
        }
        let mut found = 0;
        // Newest first: a row that borrows its prompt goes before the one that
        // has it.
        let mut cursor = through + 1;
        while cursor > 1 {
            let page = self.store().read(move |conn| -> Result<_, Failure> {
                let sql = format!(
                    "SELECT event.sequence, event.stream_id, {PRUNABLE}, {UNCLEAR}
                    FROM orchestration_events AS event
                    WHERE event.sequence < ?1 ORDER BY event.sequence DESC LIMIT {PAGE}"
                );
                let mut statement = conn.prepare_cached(&sql)?;
                let rows = statement.query_map([cursor], |row| {
                    let old = row.get::<_, i64>(2)? == 1;
                    let unclear = row.get::<_, Option<String>>(3)?;
                    Ok(((row.get(0)?, row.get(1)?), old, unclear))
                })?;
                Ok(rows.collect::<Result<Vec<_>, _>>()?)
            });
            let page: Vec<((i64, String), bool, Option<String>)> = page.await?;
            let next = page.last().map(|((sequence, _), ..)| *sequence);
            let full = page.len() == PAGE;
            // It stays, and what it borrows is older.
            borrowed
                .unclear
                .extend(page.iter().filter_map(|(.., stream)| stream.clone()));
            let mut old: Vec<(i64, String)> = { page.into_iter() }
                .filter(|((sequence, stream), old, _)| *old && !borrowed.needs(*sequence, stream))
                .map(|(event, ..)| event)
                .collect();
            if act == Act::Count {
                found += old.len() as u64;
            } else if !old.is_empty() {
                report.deletes();
                let delete = pace.write(|| {
                    self.store().write(move |tx| -> Result<_, Failure> {
                        // What was written since may borrow a prompt from these.
                        let last = borrowed_since(tx, &mut borrowed, seen)?;
                        old.retain(|(sequence, stream)| !borrowed.needs(*sequence, stream));
                        let old: Vec<i64> = old.into_iter().map(|(sequence, _)| sequence).collect();
                        Ok((delete_events(tx, &old, through)?, borrowed, last))
                    })
                });
                let gone;
                (gone, borrowed, seen) = delete.await?;
                found += gone as u64;
            }
            if let Some(sequence) = next {
                let of = through + 1 - bounds.first;
                report.so_far(through + 1 - sequence, of, found);
            }
            pace.rest().await;
            match next {
                Some(sequence) if full => cursor = sequence,
                _ => break,
            }
        }
        Ok(found)
    }

    /// What the events after `after` borrow, and the last ones of each stream,
    /// which stay although they are old. Also the streams up to `after` with an
    /// event that cannot be read, so that all of such a stream is left alone.
    async fn borrowed(
        &self,
        after: i64,
        through: i64,
        pace: &mut Pace,
        report: &mut Report,
    ) -> Result<Borrowed, Failure> {
        let mut borrowed = Borrowed::default();
        let mut cursor = 0;
        while cursor < after {
            let end = after.min(cursor + WINDOW);
            let page = self.store().read(move |conn| -> Result<_, Failure> {
                let sql = format!(
                    "SELECT event.stream_id FROM orchestration_events AS event
                    WHERE event.sequence > ?1 AND event.sequence <= ?2
                      AND ({UNCLEAR}) IS NOT NULL"
                );
                let mut statement = conn.prepare_cached(&sql)?;
                let rows = statement.query_map([cursor, end], |row| row.get::<_, String>(0))?;
                Ok(rows.collect::<Result<Vec<_>, _>>()?)
            });
            borrowed.unclear.extend(page.await?);
            cursor = end;
            report.looked("rows that cannot be read", cursor, Some(after));
        }
        let mut cursor = after;
        while cursor < through {
            let end = through.min(cursor + WINDOW);
            let page = self.store().read(move |conn| -> Result<_, Failure> {
                let sql = format!(
                    "SELECT {BORROWED}, {UNCLEAR} FROM orchestration_events AS event
                    WHERE event.sequence > ?1 AND event.sequence <= ?2"
                );
                let mut statement = conn.prepare_cached(&sql)?;
                let rows =
                    statement.query_map([cursor, end], |row| Ok((row.get(0)?, row.get(1)?)))?;
                Ok(rows.collect::<Result<Vec<_>, _>>()?)
            });
            page.await?.into_iter().for_each(|row| borrowed.add(row));
            cursor = end;
            report.looked("newer rows", cursor - after, Some(through - after));
            pace.rest().await;
        }
        type Head = (String, String, Option<i64>, Option<String>);
        let mut below: Option<(String, String)> = None;
        loop {
            let (kind, stream) = below.unzip();
            let page = self
                .store()
                .read(move |conn| -> Result<Vec<Head>, Failure> {
                    let sql = format!(
                        "{STREAM_HEADS}
                    SELECT heads.aggregate_kind, heads.stream_id, {BORROWED}, {UNCLEAR}
                    FROM heads
                    LEFT JOIN orchestration_events AS event ON event.sequence = heads.sequence
                    WHERE heads.n > 0
                    ORDER BY heads.n"
                    );
                    let mut statement = conn.prepare_cached(&sql)?;
                    let rows = statement.query_map(params![kind, stream, HEADS as i64], |row| {
                        Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
                    })?;
                    Ok(rows.collect::<Result<_, _>>()?)
                });
            let page = page.await?;
            let full = page.len() == HEADS;
            below = None;
            for (kind, stream, prompt, unclear) in page {
                borrowed.add((prompt, unclear));
                below = Some((kind, stream));
            }
            report.looked("the last row of each thread", 0, None);
            pace.rest().await;
            if !full {
                return Ok(borrowed);
            }
        }
    }

    async fn prune_imported_events(
        &self,
        act: Act,
        bounds: &Bounds,
        pace: &mut Pace,
        report: &mut Report,
    ) -> Result<u64, Failure> {
        let through = bounds.head;
        let mut found = 0;
        let mut cursor = 0;
        loop {
            let page = self.store().read(move |conn| -> Result<_, Failure> {
                let sql = format!(
                    "SELECT event.sequence, {IMPORTED_EVENT} FROM orchestration_events AS event
                      INDEXED BY idx_orchestration_events_application_sequence
                    WHERE event.application_event_version = 1
                      AND event.sequence > ?1 AND event.sequence <= ?2
                    ORDER BY event.sequence ASC LIMIT {PAGE}"
                );
                let mut statement = conn.prepare_cached(&sql)?;
                let rows = statement.query_map([cursor, through], |row| {
                    Ok((row.get::<_, i64>(0)?, row.get::<_, bool>(1)?))
                })?;
                Ok(rows.collect::<Result<Vec<_>, _>>()?)
            });
            let page = page.await?;
            let old: Vec<i64> = { page.iter() }
                .filter_map(|&(sequence, imported)| imported.then_some(sequence))
                .collect();
            if act == Act::Count {
                found += old.len() as u64;
            } else if !old.is_empty() {
                report.deletes();
                let delete = pace.write(|| {
                    self.store()
                        .write(move |tx| delete_imported_events(tx, &old))
                });
                found += delete.await? as u64;
            }
            if let Some(&(sequence, _)) = page.last() {
                report.so_far(sequence, bounds.last_old, found);
            }
            pace.rest().await;
            match page.last() {
                Some(&(sequence, _)) if page.len() == PAGE => cursor = sequence,
                _ => return Ok(found),
            }
        }
    }

    /// Also returns the last receipt that stays because its thread is not
    /// imported yet, or 0.
    async fn prune_imported_receipts(
        &self,
        act: Act,
        bounds: &Bounds,
        pace: &mut Pace,
        report: &mut Report,
    ) -> Result<(u64, i64), Failure> {
        let through = bounds.receipts();
        let (mut found, mut left) = (0, 0);
        let mut cursor = 0;
        loop {
            let page = self.store().read(move |conn| -> Result<_, Failure> {
                let sql = format!(
                    "SELECT receipt.rowid, {IMPORTED_RECEIPT}
                    FROM orchestration_command_receipts AS receipt
                    WHERE receipt.command_type = 'legacy' AND receipt.aggregate_kind = 'thread'
                      AND receipt.rowid > ?1 AND receipt.rowid <= ?2
                    ORDER BY receipt.rowid ASC LIMIT {PAGE}"
                );
                let mut statement = conn.prepare_cached(&sql)?;
                let rows = statement.query_map([cursor, through], |row| {
                    Ok((row.get::<_, i64>(0)?, row.get::<_, bool>(1)?))
                })?;
                Ok(rows.collect::<Result<Vec<_>, _>>()?)
            });
            let page = page.await?;
            let mut old = Vec::new();
            for &(rowid, imported) in &page {
                match imported {
                    true => old.push(rowid),
                    false => left = rowid,
                }
            }
            if act == Act::Count {
                found += old.len() as u64;
            } else if !old.is_empty() {
                report.deletes();
                let delete = pace.write(|| {
                    self.store()
                        .write(move |tx| delete_imported_receipts(tx, &old))
                });
                found += delete.await? as u64;
            }
            if let Some(&(rowid, _)) = page.last() {
                report.so_far(rowid, through, found);
            }
            pace.rest().await;
            match page.last() {
                Some(&(rowid, _)) if page.len() == PAGE => cursor = rowid,
                _ => return Ok((found, left)),
            }
        }
    }

    /// Effects that were done or cancelled more than a week ago
    /// (`pruneSettled`). Returns how many went.
    pub async fn prune_settled_effects(&self) -> Result<u64, PruneError> {
        let settled = self.prune_effects(&mut Pace::none()).await;
        settled.map_err(PruneError)
    }

    pub(crate) async fn prune_effects(&self, pace: &mut Pace) -> Result<u64, Failure> {
        let before = self.0.now().epoch_millis() - RETAINED_EFFECTS;
        let Some(before) = Timestamp::from_epoch_millis(before) else {
            return Ok(0);
        };
        let before = before.to_string();
        let what = "effects that ended";
        let at = before.clone();
        let count = self.store().read(move |conn| -> Result<i64, Failure> {
            let sql =
                format!("SELECT COUNT(*) FROM orchestration_v2_effect_outbox WHERE {SETTLED}");
            Ok(conn.query_row(&sql, [at], |row| row.get(0))?)
        });
        let counted = u64::try_from(count.await?).unwrap_or(0);
        announce(what, counted);
        if counted == 0 {
            return Ok(0);
        }
        let mut deleted = 0;
        loop {
            let before = before.clone();
            let delete = pace.write(|| {
                self.store().write(move |tx| -> Result<usize, Failure> {
                    let sql = format!(
                        "DELETE FROM orchestration_v2_effect_outbox WHERE rowid IN (
                          SELECT rowid FROM orchestration_v2_effect_outbox
                          WHERE {SETTLED} LIMIT {EFFECTS})"
                    );
                    Ok(tx.execute(&sql, [before])?)
                })
            });
            let gone = delete.await?;
            deleted += gone as u64;
            if gone < EFFECTS {
                conclude(what, counted, deleted);
                return Ok(deleted);
            }
            pace.rest().await;
        }
    }
}

#[cfg(test)]
mod tests {
    use talia_store::{Options, StateDir, Store};

    use super::*;

    /// Each statement is given every row there is.
    #[tokio::test]
    async fn what_deletes_takes_only_rows_that_may_go() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Options::new(StateDir::new(directory.path())));
        let store = store.await.unwrap();
        let write = store.write(|tx| -> Result<_, Failure> {
            let event = |sequence: i64, stream: &str, version: i64, kind: &str, payload: &str| {
                tx.execute(
                    "INSERT INTO orchestration_events (sequence, event_id, aggregate_kind,
                      stream_id, stream_version, event_type, occurred_at, actor_kind,
                      payload_json, metadata_json, application_event_version)
                    VALUES (?1, 'event:' || ?1, 'thread', ?2, ?1, ?4, '', 'server', ?5, '{}', ?3)",
                    params![sequence, stream, version, kind, payload],
                )
            };
            event(1, "a", 2, "thread.created", "{}")?;
            event(2, "a", 2, "run.updated", r#"{"status":"running"}"#)?;
            event(3, "a", 2, "message.updated", "{oh")?;
            event(4, "imported", 1, "thread.message-appended", "{}")?;
            event(5, "pending", 1, "thread.message-appended", "{}")?;
            event(6, "a", 2, "message.updated", "{}")?;
            event(7, "a", 2, "message.updated", "{}")?;
            event(8, "a", 2, "message.updated", "{}")?;
            for (thread, at) in [("imported", Some("")), ("pending", None)] {
                tx.execute(
                    "INSERT INTO orchestration_v2_legacy_imports (thread_id, source_updated_at,
                      shell_imported_at, transcript_imported_at) VALUES (?1, '', '', ?2)",
                    params![thread, at],
                )?;
                for command in ["legacy", "message.dispatch"] {
                    tx.execute(
                        "INSERT INTO orchestration_command_receipts (command_id, aggregate_kind,
                          aggregate_id, command_type, accepted_at, result_sequence, status)
                        VALUES (?1 || ?2, 'thread', ?1, ?2, '', 1, 'accepted')",
                        params![thread, command],
                    )?;
                }
            }
            let all: Vec<i64> = (1..=8).collect();
            let gone = (
                delete_events(tx, &all, 6)?,
                delete_imported_events(tx, &all)?,
                delete_imported_receipts(tx, &all)?,
            );
            let sql = "SELECT group_concat(sequence) FROM (
                SELECT sequence FROM orchestration_events ORDER BY sequence)";
            let left: String = tx.query_row(sql, [], |row| row.get(0))?;
            Ok((gone, left))
        });
        let (gone, left) = write.await.unwrap();
        assert_eq!(gone, (1, 1, 1));
        assert_eq!(left, "1,2,3,5,7,8");
    }
}
