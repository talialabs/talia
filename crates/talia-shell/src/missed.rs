//! What a client missed since the sequence it has (`planShellResume`,
//! `ShellChangeLog.ts`).
//!
//! Upstream reads the events again, and keeps the last change of 50 threads in
//! memory for when there are too many. Here the log itself says which threads and
//! projects changed: whatever it deletes, the newest event of each stays
//! (`talia-log`'s `prune.rs` and `purge.rs`). So this holds over any time and after
//! a restart, and no event is loaded for it.

use std::collections::HashSet;

use talia_store::rusqlite::{Connection, OptionalExtension as _};

use crate::ReadError;
use crate::read;
use crate::trim;

/// Up to this many events behind, a client gets every row that changed: they are
/// no more than that.
const MAX_GAP: i64 = 1_000;
/// Further behind, only as many rows as are less than a snapshot.
const MAX_CHANGED: usize = 50;

/// Each id once, by the index: the ids are few, their events are many.
const PROJECTS: &str = "WITH RECURSIVE streams(id) AS (
    SELECT MIN(stream_id) FROM orchestration_events WHERE aggregate_kind = 'project'
    UNION ALL
    SELECT (SELECT MIN(stream_id) FROM orchestration_events
        WHERE aggregate_kind = 'project' AND stream_id > streams.id)
      FROM streams WHERE streams.id IS NOT NULL)
  SELECT id, (SELECT MAX(sequence) FROM orchestration_events
      WHERE aggregate_kind = 'project' AND stream_id = streams.id) AS last
    FROM streams WHERE id IS NOT NULL AND last > ?1 ORDER BY last";
const THREADS: &str = "WITH RECURSIVE streams(id) AS (
    SELECT MIN(stream_id) FROM orchestration_events
      INDEXED BY idx_orchestration_events_agent_stream_sequence
      WHERE application_event_version = 2 AND aggregate_kind = 'thread'
    UNION ALL
    SELECT (SELECT MIN(stream_id) FROM orchestration_events
        INDEXED BY idx_orchestration_events_agent_stream_sequence
        WHERE application_event_version = 2 AND aggregate_kind = 'thread'
          AND stream_id > streams.id)
      FROM streams WHERE streams.id IS NOT NULL)
  SELECT id, (SELECT MAX(sequence) FROM orchestration_events
      INDEXED BY idx_orchestration_events_agent_stream_sequence
      WHERE application_event_version = 2 AND aggregate_kind = 'thread'
        AND stream_id = streams.id) AS last
    FROM streams WHERE id IS NOT NULL AND last > ?1 ORDER BY last";

/// The last event of `?1` after `?2` that a subagent's row shows: `is_transcript`
/// of `stream.rs`, as SQL.
const SHOWN: &str = "SELECT MAX(sequence) FROM orchestration_events
    INDEXED BY idx_orchestration_events_agent_stream_sequence
    WHERE application_event_version = 2 AND aggregate_kind = 'thread'
      AND stream_id = ?1 AND sequence > ?2
      AND CASE event_type
        WHEN 'provider-turn.updated' THEN 0
        WHEN 'message.updated' THEN 0
        WHEN 'turn-item.updated' THEN json_extract(payload_json, '$.type')
          IN ('user_message', 'secret_request', 'link_request')
        WHEN 'node.updated' THEN json_extract(payload_json, '$.kind') = 'root_turn'
          AND json_extract(payload_json, '$.runId') IS NULL
        ELSE 1 END";

/// The last change of each thread and project after a cursor.
pub(crate) struct Missed {
    /// Nothing after this is in here.
    pub through: i64,
    pub threads: Vec<(String, i64)>,
    pub projects: Vec<(String, i64)>,
    pub subagents: HashSet<String>,
}

fn changed(conn: &Connection, sql: &str, after: i64) -> Result<Vec<(String, i64)>, ReadError> {
    let mut statement = conn.prepare_cached(sql)?;
    let rows = statement.query_map([after], |row| Ok((row.get(0)?, row.get(1)?)))?;
    Ok(rows.collect::<talia_store::rusqlite::Result<_>>()?)
}

/// `None` when a client that has `after` needs a snapshot. To run in one
/// transaction.
pub(crate) fn since(conn: &Connection, after: i64) -> Result<Option<Missed>, ReadError> {
    let through = read::latest_sequence(conn)?;
    if after > through {
        return Ok(None);
    }
    let mut missed = Missed {
        through,
        threads: Vec::new(),
        projects: Vec::new(),
        subagents: HashSet::new(),
    };
    if after < through {
        missed.threads = changed(conn, THREADS, after)?;
        missed.projects = changed(conn, PROJECTS, after)?;
    }
    let is_near = through - after <= MAX_GAP;
    if !is_near && missed.threads.len() + missed.projects.len() > MAX_CHANGED {
        return Ok(None);
    }
    missed.subagents = trim::Facts::of(&trim::index(conn)?).subagent_ids;
    // Else what a row shows may be deleted already, or too much to look through.
    // A row too many does no harm.
    if is_near && after >= read::pruned_through(conn)? {
        let mut shown = Vec::with_capacity(missed.threads.len());
        for (id, last) in missed.threads {
            let last = if missed.subagents.contains(&id) {
                let mut statement = conn.prepare_cached(SHOWN)?;
                let found = statement.query_row((&id, after), |row| row.get(0));
                found.optional()?.flatten()
            } else {
                Some(last)
            };
            shown.extend(last.map(|last| (id, last)));
        }
        missed.threads = shown;
    }
    Ok(Some(missed))
}
