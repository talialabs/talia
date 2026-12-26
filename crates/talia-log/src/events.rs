//! The rows of `orchestration_events` (`persistence/OrchestrationEventStore.ts`).
//! Only the agent events of the orchestration are written and read here.

use std::sync::{Mutex, PoisonError};

use indexmap::IndexMap;
use serde_json::{Map, Value};
use talia_model::*;
use talia_store::WriteTx;
use talia_store::rusqlite::{Connection, OptionalExtension, ToSql, params_from_iter};

use crate::error::Failure;

/// How many prompts are remembered to store a repeated one once.
const PROMPT_HINTS: usize = 4096;

/// For a subagent or its turn item: the sequence of the row that holds its
/// prompt in full. A wrong entry only costs the saving, the insert checks it.
#[derive(Default)]
pub(crate) struct Prompts(Mutex<IndexMap<String, i64>>);

impl Prompts {
    fn get(&self, key: &str) -> Option<i64> {
        let prompts = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        prompts.get(key).copied()
    }

    fn keep(&self, key: String, sequence: i64) {
        let mut prompts = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        prompts.shift_remove(&key);
        prompts.insert(key, sequence);
        if prompts.len() > PROMPT_HINTS {
            prompts.shift_remove_index(0);
        }
    }
}

fn prompt_of(event: &Event) -> Option<(String, &str)> {
    let (id, prompt) = match &event.body {
        EventBody::SubagentUpdated(subagent) => (subagent.id.as_str(), &subagent.prompt),
        EventBody::TurnItemUpdated(item) => match item.as_ref() {
            TurnItem::Subagent(item) => (item.id.as_str(), &item.prompt),
            _ => return None,
        },
        _ => return None,
    };
    let key = format!("{}:{}:{id}", event.thread_id, event.body.kind());
    Some((key, prompt))
}

fn metadata_json(event: &Event) -> Result<String, Failure> {
    let mut metadata = Map::new();
    let mut add = |key: &str, value: Option<&str>| {
        if let Some(value) = value {
            metadata.insert(key.to_owned(), Value::from(value));
        }
    };
    add("runId", event.run_id.as_ref().map(|id| id.as_str()));
    add("nodeId", event.node_id.as_ref().map(|id| id.as_str()));
    add("driver", event.driver.as_ref().map(|id| id.as_str()));
    add(
        "providerInstanceId",
        event.provider_instance_id.as_ref().map(|id| id.as_str()),
    );
    add(
        "rawEventId",
        event.raw_event_id.as_ref().map(|id| id.as_str()),
    );
    if event.cleanup {
        metadata.insert("cleanup".to_owned(), Value::Bool(true));
    }
    Ok(talia_json::to_string(&metadata)?)
}

const COLUMNS: &str = "event_id, aggregate_kind, stream_id, stream_version, event_type, \
    occurred_at, command_id, causation_event_id, correlation_id, actor_kind, payload_json, \
    metadata_json, application_event_version";

fn insert_sql(payload: &str) -> String {
    format!(
        "INSERT INTO orchestration_events ({COLUMNS}) VALUES (?1, 'thread', ?2, \
         COALESCE((SELECT MAX(stream_version) + 1 FROM orchestration_events \
         WHERE aggregate_kind = 'thread' AND stream_id = ?2), 0), \
         ?3, ?4, ?5, NULL, ?5, ?6, {payload}, ?8, 2) RETURNING sequence, \
         json_type(payload_json, '$.promptSequence') IS NULL"
    )
}

/// The payload without its prompt, when row `?9` still holds the same prompt.
const PAYLOAD_WITH_HINT: &str = "CASE WHEN EXISTS (SELECT 1 FROM orchestration_events \
    WHERE sequence = ?9 AND aggregate_kind = 'thread' AND stream_id = ?2 \
    AND json_type(payload_json, '$.promptSequence') IS NULL \
    AND json_extract(payload_json, '$.prompt') = ?10) \
    THEN json_set(?7, '$.prompt', '', '$.promptSequence', CAST(?9 AS INTEGER)) ELSE ?7 END";

pub(crate) struct Appended {
    pub events: Vec<StoredEvent>,
    /// The stored size of each event, for the live buffers of clients.
    pub sizes: Vec<usize>,
}

pub(crate) fn append(
    tx: &WriteTx<'_>,
    prompts: &Prompts,
    command_id: Option<&CommandId>,
    events: Vec<Event>,
) -> Result<Appended, Failure> {
    let mut appended = Appended {
        events: Vec::with_capacity(events.len()),
        sizes: Vec::with_capacity(events.len()),
    };
    if events.is_empty() {
        return Ok(appended);
    }
    let plain = insert_sql("?7");
    let hinted = insert_sql(PAYLOAD_WITH_HINT);
    for event in events {
        let payload = talia_json::to_string(&event.body.payload_json()?)?;
        let metadata = metadata_json(&event)?;
        let occurred_at = event.occurred_at.to_string();
        let actor = if event.raw_event_id.is_some() {
            "provider"
        } else {
            "server"
        };
        let prompt = prompt_of(&event);
        let hint = prompt.as_ref().and_then(|(key, _)| prompts.get(key));
        let command = command_id.map(|id| id.as_str());
        let kind = event.body.kind();
        let mut values: Vec<&dyn ToSql> = Vec::with_capacity(10);
        let id = event.id.as_str();
        let thread = event.thread_id.as_str();
        let base: [&dyn ToSql; 8] = [
            &id,
            &thread,
            &kind,
            &occurred_at,
            &command,
            &actor,
            &payload,
            &metadata,
        ];
        values.extend(base);
        let well_formed;
        if let (Some(hint), Some((_, prompt))) = (&hint, &prompt) {
            well_formed = talia_json::utf16::to_well_formed(prompt);
            values.push(hint);
            values.push(&well_formed);
        }
        let sql = if values.len() > 8 { &hinted } else { &plain };
        let (sequence, full_prompt): (i64, bool) = tx
            .prepare_cached(sql)?
            .query_row(params_from_iter(values), |row| {
                Ok((row.get(0)?, row.get(1)?))
            })?;
        if let Some((key, _)) = prompt {
            let anchor = match hint {
                Some(hint) if !full_prompt => hint,
                _ => sequence,
            };
            prompts.keep(key, anchor);
        }
        appended.sizes.push(payload.len() + metadata.len() + 200);
        appended.events.push(StoredEvent {
            sequence,
            command_id: command_id.cloned(),
            event,
        });
    }
    Ok(appended)
}

/// Which stored events to read, in sequence order.
#[derive(Clone, Default)]
pub(crate) struct Range {
    pub after: i64,
    pub through: Option<i64>,
    pub thread_id: Option<ThreadId>,
    pub command_id: Option<CommandId>,
    pub kind: Option<&'static str>,
}

pub(crate) struct Page {
    pub events: Vec<StoredEvent>,
    /// The last row read, also a skipped one.
    pub last: Option<i64>,
    pub rows: usize,
}

/// A repeated prompt is put back from the row that holds it.
const PAYLOAD: &str = "CASE WHEN event_type IN ('subagent.updated', 'turn-item.updated') \
    AND json_type(payload_json, '$.promptSequence') = 'integer' \
    THEN json_set(json_remove(payload_json, '$.promptSequence'), '$.prompt', \
    (SELECT json_extract(anchor.payload_json, '$.prompt') FROM orchestration_events AS anchor \
    WHERE anchor.sequence = json_extract(orchestration_events.payload_json, '$.promptSequence'))) \
    ELSE payload_json END";

/// `limit` rows at most. A type this build does not know is an error, or is
/// left out with `skip_unknown`, as upstream does for a client's replay.
pub(crate) fn read(
    conn: &Connection,
    range: &Range,
    limit: usize,
    skip_unknown: bool,
) -> Result<Page, Failure> {
    let through = range.through.unwrap_or(i64::MAX);
    let limit_value = i64::try_from(limit).unwrap_or(i64::MAX);
    let mut values: Vec<&dyn ToSql> = vec![&range.after, &through, &limit_value];
    let thread_id = range.thread_id.as_ref().map(|id| id.as_str());
    let command_id = range.command_id.as_ref().map(|id| id.as_str());
    let mut conditions = String::new();
    let wanted = [
        ("stream_id", thread_id.as_ref().map(|v| v as &dyn ToSql)),
        ("command_id", command_id.as_ref().map(|v| v as &dyn ToSql)),
        ("event_type", range.kind.as_ref().map(|v| v as &dyn ToSql)),
    ];
    for (column, value) in wanted {
        if let Some(value) = value {
            values.push(value);
            conditions.push_str(&format!(" AND {column} = ?{}", values.len()));
        }
    }
    // Otherwise the sequence index wins, and the events of a command or of a
    // thread are looked for among all.
    let index = if command_id.is_some() {
        " INDEXED BY idx_orch_events_command_id"
    } else if thread_id.is_some() {
        " INDEXED BY idx_orchestration_events_agent_stream_sequence"
    } else {
        ""
    };
    let sql = format!(
        "SELECT sequence, event_id, command_id, stream_id, event_type, occurred_at, \
         {PAYLOAD}, metadata_json FROM orchestration_events{index} \
         WHERE sequence > ?1 AND sequence <= ?2 AND application_event_version = 2 \
         AND aggregate_kind = 'thread'{conditions} ORDER BY sequence ASC LIMIT ?3"
    );
    let mut statement = conn.prepare_cached(&sql)?;
    let mut rows = statement.query(params_from_iter(values))?;
    let mut page = Page {
        events: Vec::new(),
        last: None,
        rows: 0,
    };
    while let Some(row) = rows.next()? {
        let sequence: i64 = row.get(0)?;
        page.last = Some(sequence);
        page.rows += 1;
        let kind: String = row.get(4)?;
        let payload: String = row.get(6)?;
        let body = EventBody::from_json(&kind, talia_json::from_str::<Value>(&payload)?);
        let Some(body) = body else {
            if skip_unknown {
                tracing::warn!(sequence, "skipping an event with an unknown type");
                continue;
            }
            return Err(Failure::UnknownEvent { kind, sequence });
        };
        let metadata: String = row.get(7)?;
        let mut metadata: Map<String, Value> = talia_json::from_str(&metadata)?;
        let occurred_at: String = row.get(5)?;
        let cleanup = metadata.get("cleanup") == Some(&Value::Bool(true));
        let mut text = |key: &str| match metadata.remove(key) {
            Some(Value::String(text)) => Some(text),
            _ => None,
        };
        let draft = EventDraft {
            thread_id: id(row.get(3)?)?,
            run_id: text("runId").map(id).transpose()?,
            node_id: text("nodeId").map(id).transpose()?,
            driver: text("driver").map(id).transpose()?,
            provider_instance_id: text("providerInstanceId").map(id).transpose()?,
            raw_event_id: text("rawEventId").map(id).transpose()?,
            cleanup,
            occurred_at: Timestamp::parse(&occurred_at)?,
            body: body?,
        };
        let command_id: Option<String> = row.get(2)?;
        page.events.push(StoredEvent {
            sequence,
            command_id: command_id.map(id).transpose()?,
            event: draft.with_id(id(row.get(1)?)?),
        });
    }
    Ok(page)
}

/// An id from a column, checked the way upstream's decoder checks it.
pub(crate) fn id<T: serde::de::DeserializeOwned>(text: String) -> Result<T, Failure> {
    Ok(serde_json::from_value(Value::String(text))?)
}

/// The last sequence of one thread's events, or of all agent events; 0 when
/// there is none.
pub(crate) fn latest_sequence(
    conn: &Connection,
    thread_id: Option<&ThreadId>,
) -> Result<i64, Failure> {
    // The planner can otherwise pick a covering index and scan every event.
    let sql = match thread_id {
        None => {
            "SELECT MAX(sequence) FROM orchestration_events \
             INDEXED BY idx_orchestration_events_application_sequence \
             WHERE application_event_version = 2 AND aggregate_kind = 'thread'"
        }
        Some(_) => {
            "SELECT MAX(sequence) FROM orchestration_events \
             INDEXED BY idx_orchestration_events_agent_stream_sequence \
             WHERE application_event_version = 2 AND aggregate_kind = 'thread' \
             AND stream_id = ?1"
        }
    };
    let values = thread_id.map(|id| id.as_str());
    let last: Option<Option<i64>> = conn
        .prepare_cached(sql)?
        .query_row(params_from_iter(values), |row| row.get(0))
        .optional()?;
    Ok(last.flatten().unwrap_or(0))
}
