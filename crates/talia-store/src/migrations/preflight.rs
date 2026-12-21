//! Migrations 50, 64 and 66 rewrite rows in JavaScript and are older than any
//! database made in the last two months. They are not ported: a database with
//! rows they would change is refused before anything is written.

use rusqlite::Connection;

use super::{column_exists, table_exists};
use crate::error::{Error, Result};

pub(super) fn refuse_unported(conn: &Connection, latest: u32, through: u32) -> Result<()> {
    let due = |id: u32| latest < id && id <= through;
    if due(50) && column_exists(conn, "projection_threads", "linked_pull_request_json")? {
        refuse_if(
            conn,
            "SELECT 1 FROM projection_threads WHERE linked_pull_request_json IS NOT NULL",
            "50_ProjectionThreadPullRequests",
        )?;
    }
    if due(64) && latest >= 55 {
        let rows = "json_valid(payload_json) AND json_type(payload_json, '$.pullRequests') IS NULL \
                    AND json_type(payload_json, '$.linkedPullRequest') = 'object'";
        refuse_if(
            conn,
            &format!("SELECT 1 FROM orchestration_v2_projection_threads WHERE {rows}"),
            "64_CanonicalizeThreadPullRequestLinks",
        )?;
        refuse_if(
            conn,
            &format!(
                "SELECT 1 FROM orchestration_events WHERE application_event_version = 2 \
                 AND aggregate_kind = 'thread' AND event_type LIKE 'thread.%' AND {rows}"
            ),
            "64_CanonicalizeThreadPullRequestLinks",
        )?;
    }
    if due(66) && table_exists(conn, "orchestration_events")? {
        // Before 55 every event is a V1 event and the column does not exist.
        let v1 = if column_exists(conn, "orchestration_events", "application_event_version")? {
            "AND application_event_version = 1"
        } else {
            ""
        };
        refuse_if(
            conn,
            &SWEEPS.replace("{v1}", v1),
            "66_RepairClientSettlementTimestamps",
        )?;
    }
    Ok(())
}

fn refuse_if(conn: &Connection, query: &str, migration: &str) -> Result<()> {
    if !conn.prepare(query)?.exists([])? {
        return Ok(());
    }
    Err(Error::Migration(format!(
        "This database holds data from an older server that talia cannot upgrade (migration \
         {migration}). Start upstream's server on it once, so that it upgrades the database, then \
         start talia again. Nothing was changed."
    )))
}

/// Upstream's query for the threads that a client settled in one sweep.
const SWEEPS: &str = "
WITH
legacy_settlements AS (
  SELECT stream_id AS thread_id, occurred_at, unixepoch(occurred_at, 'subsec') AS occurred_seconds
  FROM orchestration_events
  WHERE aggregate_kind = 'thread' AND event_type = 'thread.settled' AND actor_kind = 'client'
    {v1}
    AND json_type(payload_json, '$.settledAt') = 'text'
    AND json_extract(payload_json, '$.settledAt') = occurred_at
    AND json_extract(metadata_json, '$.origin.appVersion') IN ('0.0.35', '0.0.36', '0.0.37', '0.0.38')
    AND julianday(occurred_at) < julianday('2026-09-05T00:00:00.000Z')
),
ordered AS (
  SELECT thread_id, occurred_at, occurred_seconds,
    occurred_seconds - LAG(occurred_seconds) OVER (ORDER BY occurred_seconds, thread_id)
      AS gap_seconds
  FROM legacy_settlements
),
clustered AS (
  SELECT thread_id, occurred_at, occurred_seconds,
    SUM(CASE WHEN gap_seconds IS NULL OR gap_seconds > 30 THEN 1 ELSE 0 END)
      OVER (ORDER BY occurred_seconds, thread_id) AS cluster_id
  FROM ordered
)
SELECT 1 FROM clustered
GROUP BY cluster_id
HAVING COUNT(DISTINCT thread_id) >= 10
  AND MAX(occurred_seconds) - MIN(occurred_seconds) <= 120";
