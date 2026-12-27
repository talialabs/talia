//! The events a reconnecting client missed, when there are few enough of them
//! to be cheaper than a snapshot (`ws.ts`, `OrchestrationEventStore.ts`).

use serde_json::{Map, Value};
use talia_model::{Event, EventBody, ThreadId};
use talia_store::rusqlite::{Connection, OptionalExtension as _, params};
use talia_timeline::read::snapshot_sequence;

use crate::coalesce::coalesce;
use crate::{Live, StreamError};

const MAX_EVENTS: i64 = 128;
const MAX_PAYLOAD_BYTES: i64 = 1_048_576;
const MAX_ENCODED_BYTES: usize = 1_048_576;

/// A stored `subagent.updated` or `turn-item.updated` may name the event that
/// holds its prompt instead of repeating it.
const PAYLOAD: &str = "CASE
    WHEN orchestration_events.event_type IN ('subagent.updated', 'turn-item.updated')
      AND json_type(orchestration_events.payload_json, '$.promptSequence') = 'integer'
    THEN json_set(
      json_remove(orchestration_events.payload_json, '$.promptSequence'),
      '$.prompt',
      (SELECT json_extract(anchor.payload_json, '$.prompt')
       FROM orchestration_events AS anchor
       WHERE anchor.sequence = json_extract(orchestration_events.payload_json, '$.promptSequence'))
    )
    ELSE orchestration_events.payload_json
  END";

/// Without it SQLite can look for them among the events of all threads.
const BY_THREAD: &str = "idx_orchestration_events_agent_stream_sequence";
const OF_THREAD: &str = "application_event_version = 2 AND aggregate_kind = 'thread'
    AND stream_id = ?1 AND sequence > ?2 AND sequence <= ?3";

fn pruned_through(conn: &Connection) -> Result<i64, StreamError> {
    let sequence = conn
        .query_row(
            "SELECT last_sequence FROM orchestration_v2_projection_metadata
             WHERE projection_name = 'event-log-pruned-through'",
            [],
            |row| row.get(0),
        )
        .optional()?;
    Ok(sequence.unwrap_or(0))
}

struct Stats {
    events: i64,
    payload_bytes: i64,
    has_create: bool,
}

fn stats(
    conn: &Connection,
    thread_id: &ThreadId,
    after: i64,
    through: i64,
) -> Result<Stats, StreamError> {
    let sql = format!(
        "SELECT COUNT(*), COALESCE(SUM(payload_bytes), 0),
                COALESCE(MAX(event_type = 'thread.created'), 0)
         FROM (
           SELECT octet_length({PAYLOAD}) AS payload_bytes, event_type
           FROM orchestration_events INDEXED BY {BY_THREAD}
           WHERE {OF_THREAD}
           ORDER BY sequence ASC
           LIMIT ?4
         )"
    );
    let stats = conn.query_row(
        &sql,
        params![thread_id.as_str(), after, through, MAX_EVENTS + 1],
        |row| {
            Ok(Stats {
                events: row.get(0)?,
                payload_bytes: row.get(1)?,
                has_create: row.get::<_, i64>(2)? != 0,
            })
        },
    )?;
    Ok(stats)
}

/// Whether the thread has a shell, which a deleted one does not.
fn exists(conn: &Connection, thread_id: &ThreadId) -> Result<bool, StreamError> {
    let found = conn
        .query_row(
            "SELECT 1 FROM orchestration_v2_projection_threads
             WHERE thread_id = ?1 AND deleted_at IS NULL",
            params![thread_id.as_str()],
            |_| Ok(()),
        )
        .optional()?;
    Ok(found.is_some())
}

/// The stored events, without those of a type this version does not know.
fn read(
    conn: &Connection,
    thread_id: &ThreadId,
    after: i64,
    through: i64,
) -> Result<Vec<Live>, StreamError> {
    let sql = format!(
        "SELECT sequence, event_id, stream_id, event_type, occurred_at,
                {PAYLOAD} AS payload_json, metadata_json
         FROM orchestration_events INDEXED BY {BY_THREAD}
         WHERE {OF_THREAD}
         ORDER BY sequence ASC
         LIMIT ?4"
    );
    let mut statement = conn.prepare_cached(&sql)?;
    let mut rows = statement.query(params![thread_id.as_str(), after, through, MAX_EVENTS + 1])?;
    let mut events = Vec::new();
    while let Some(row) = rows.next()? {
        let sequence: i64 = row.get(0)?;
        let kind: String = row.get(3)?;
        if EventBody::from_json(&kind, Value::Null).is_none() {
            continue;
        }
        let payload: String = row.get(5)?;
        let metadata: String = row.get(6)?;
        let mut event = Map::new();
        event.insert("id".into(), row.get::<_, String>(1)?.into());
        event.insert("threadId".into(), row.get::<_, String>(2)?.into());
        event.insert("type".into(), kind.into());
        event.insert("occurredAt".into(), row.get::<_, String>(4)?.into());
        event.insert("payload".into(), talia_json::from_str(&payload)?);
        if let Value::Object(mut metadata) = talia_json::from_str(&metadata)? {
            for key in [
                "runId",
                "nodeId",
                "driver",
                "providerInstanceId",
                "rawEventId",
                "cleanup",
            ] {
                if let Some(value) = metadata.remove(key) {
                    event.insert(key.into(), value);
                }
            }
        }
        let event: Event = serde_json::from_value(event.into())?;
        events.push(Live { sequence, event });
    }
    Ok(events)
}

fn encoded_bytes(events: &[Live]) -> usize {
    let mut total = 0;
    for live in events {
        total += talia_contracts::stored::with(|| talia_json::to_string(&live.item()))
            .map_or(0, |text| text.len());
        if total > MAX_ENCODED_BYTES {
            break;
        }
    }
    total
}

/// What to send a client that has seen up to `after`.
pub(crate) struct Replay {
    pub events: Vec<Live>,
    /// Live events follow from here.
    pub through: i64,
}

/// `None` when the client needs a snapshot instead.
pub(crate) fn replay(
    conn: &Connection,
    thread_id: &ThreadId,
    after: i64,
) -> Result<Option<Replay>, StreamError> {
    let high_water = i64::try_from(snapshot_sequence(conn, thread_id)?).unwrap_or(i64::MAX);
    // An idle thread's cursor is its own high water: nothing was missed.
    if after > high_water || (after < high_water && after < pruned_through(conn)?) {
        return Ok(None);
    }
    let stats = stats(conn, thread_id, after, high_water)?;
    if stats.events > MAX_EVENTS || stats.payload_bytes > MAX_PAYLOAD_BYTES {
        return Ok(None);
    }
    // A retained creation event may describe a deleted thread.
    if stats.has_create && exists(conn, thread_id)? {
        return Ok(None);
    }
    let mut events = read(conn, thread_id, after, high_water)?;
    for live in &mut events {
        talia_timeline::wire::event(&mut live.event.draft.body);
    }
    // A deleted thread reads as gone: its replay starts at the deletion.
    if let Some(deletion) = events
        .iter()
        .rposition(|live| matches!(live.event.body, EventBody::ThreadDeleted(_)))
    {
        events.drain(..deletion);
    }
    let events = coalesce(events);
    if events.len() as i64 > MAX_EVENTS || encoded_bytes(&events) > MAX_ENCODED_BYTES {
        return Ok(None);
    }
    Ok(Some(Replay {
        events,
        through: high_water,
    }))
}
