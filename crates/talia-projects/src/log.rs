//! A project's share of the event log and of the command receipts
//! (`persistence/OrchestrationEventStore.ts`,
//! `persistence/OrchestrationCommandReceipts.ts`).

use talia_store::rusqlite::{self, Connection, Row, params};
use talia_store::{FromRow, Query};

/// One receipt, of a project command or a thread command.
pub(crate) struct Receipt {
    pub aggregate_kind: String,
    pub aggregate_id: String,
    pub command_type: String,
    pub status: String,
    pub error: Option<String>,
}

impl FromRow for Receipt {
    fn from_row(row: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            aggregate_kind: row.get(0)?,
            aggregate_id: row.get(1)?,
            command_type: row.get(2)?,
            status: row.get(3)?,
            error: row.get(4)?,
        })
    }
}

pub(crate) fn receipt(conn: &Connection, command_id: &str) -> talia_store::Result<Option<Receipt>> {
    conn.first(
        "SELECT aggregate_kind, aggregate_id, command_type, status, error \
         FROM orchestration_command_receipts WHERE command_id = ?1",
        [command_id],
    )
}

pub(crate) struct NewReceipt<'a> {
    pub command_id: &'a str,
    pub project_id: &'a str,
    pub command_type: &'a str,
    pub accepted_at: &'a str,
    pub result_sequence: i64,
    pub status: &'static str,
    pub error: Option<&'a str>,
}

/// False when the command id already has a receipt.
pub(crate) fn insert_receipt(
    conn: &Connection,
    receipt: &NewReceipt<'_>,
) -> talia_store::Result<bool> {
    let inserted = conn.run(
        "INSERT INTO orchestration_command_receipts (
           command_id, aggregate_kind, aggregate_id, command_type, accepted_at,
           result_sequence, status, error)
         VALUES (?1, 'project', ?2, ?3, ?4, ?5, ?6, ?7)
         ON CONFLICT(command_id) DO NOTHING",
        params![
            receipt.command_id,
            receipt.project_id,
            receipt.command_type,
            receipt.accepted_at,
            receipt.result_sequence,
            receipt.status,
            receipt.error,
        ],
    )?;
    Ok(inserted == 1)
}

pub(crate) fn set_result_sequence(
    conn: &Connection,
    command_id: &str,
    sequence: i64,
) -> talia_store::Result<()> {
    conn.run(
        "UPDATE orchestration_command_receipts SET result_sequence = ?2 WHERE command_id = ?1",
        params![command_id, sequence],
    )?;
    Ok(())
}

pub(crate) struct NewEvent<'a> {
    pub event_id: &'a str,
    pub project_id: &'a str,
    pub event_type: &'a str,
    pub occurred_at: &'a str,
    pub command_id: &'a str,
    pub payload_json: &'a str,
}

/// `inferActorKind` for an event without provider metadata.
fn actor_kind(command_id: &str) -> &'static str {
    if command_id.starts_with("provider:") {
        "provider"
    } else if command_id.starts_with("server:") {
        "server"
    } else {
        "client"
    }
}

/// Appends a project event and returns its sequence.
pub(crate) fn append(conn: &Connection, event: &NewEvent<'_>) -> talia_store::Result<i64> {
    let sequence = conn
        .prepare_cached(
            "INSERT INTO orchestration_events (
               event_id, aggregate_kind, stream_id, stream_version, event_type, occurred_at,
               command_id, causation_event_id, correlation_id, actor_kind, payload_json,
               metadata_json, application_event_version)
             VALUES (?1, 'project', ?2,
               COALESCE(
                 (SELECT stream_version + 1 FROM orchestration_events
                  WHERE aggregate_kind = 'project' AND stream_id = ?2
                  ORDER BY stream_version DESC LIMIT 1),
                 0),
               ?3, ?4, ?5, NULL, ?5, ?6, ?7, '{}', 2)
             RETURNING sequence",
        )?
        .query_row(
            params![
                event.event_id,
                event.project_id,
                event.event_type,
                event.occurred_at,
                event.command_id,
                actor_kind(event.command_id),
                event.payload_json,
            ],
            |row| row.get(0),
        )?;
    Ok(sequence)
}

struct Sequence(Option<i64>);

impl FromRow for Sequence {
    fn from_row(row: &Row<'_>) -> rusqlite::Result<Self> {
        row.get(0).map(Self)
    }
}

/// The last sequence of the log as clients count it.
pub(crate) fn latest_sequence(conn: &Connection) -> talia_store::Result<i64> {
    let found: Option<Sequence> = conn.first(
        "SELECT MAX(sequence) FROM orchestration_events \
         INDEXED BY idx_orchestration_events_application_high_water \
         WHERE aggregate_kind = 'project' \
         OR (application_event_version = 2 AND aggregate_kind = 'thread')",
        [],
    )?;
    Ok(found.and_then(|sequence| sequence.0).unwrap_or(0))
}

/// The last sequence of one thread's events.
pub(crate) fn latest_thread_sequence(
    conn: &Connection,
    thread_id: &str,
) -> talia_store::Result<i64> {
    let found: Option<Sequence> = conn.first(
        "SELECT MAX(sequence) FROM orchestration_events \
         INDEXED BY idx_orchestration_events_agent_stream_sequence \
         WHERE application_event_version = 2 AND aggregate_kind = 'thread' AND stream_id = ?1",
        [thread_id],
    )?;
    Ok(found.and_then(|sequence| sequence.0).unwrap_or(0))
}

pub(crate) struct LoggedProject {
    pub sequence: i64,
    pub project_id: String,
}

impl FromRow for LoggedProject {
    fn from_row(row: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            sequence: row.get(0)?,
            project_id: row.get(1)?,
        })
    }
}

/// Which projects changed after a sequence, in order.
pub(crate) fn project_events_after(
    conn: &Connection,
    after: i64,
    limit: u32,
) -> talia_store::Result<Vec<LoggedProject>> {
    conn.all(
        "SELECT sequence, stream_id FROM orchestration_events \
         WHERE sequence > ?1 AND aggregate_kind = 'project' \
         AND event_type IN ('project.created', 'project.meta-updated', 'project.deleted') \
         ORDER BY sequence LIMIT ?2",
        params![after, limit],
    )
}
