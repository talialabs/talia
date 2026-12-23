//! The speed of Codex requests whose rollout does not say it, from the turns
//! this server ran (`usage/CodexUsageHistory.ts`).

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use serde_json::Value;
use talia_store::rusqlite::{self, Connection};
use talia_store::{Error, Store};

use crate::records::{Record, Speed};

/// The turn a request was made in, as a rollout names it.
#[derive(Clone, PartialEq, Eq, Hash)]
pub(crate) struct Turn {
    pub session: Arc<str>,
    pub turn: Arc<str>,
    pub model: Arc<str>,
}

impl Turn {
    /// `None` for a request whose speed is known.
    pub(crate) fn of(record: &Record) -> Option<Self> {
        Some(Self {
            session: Arc::clone(&record.session),
            turn: Arc::clone(record.unresolved.as_ref()?),
            model: Arc::clone(&record.model),
        })
    }
}

/// The first running event of an attempt holds the selection it was asked with,
/// before anything steered it. One without a selection does not fall through to
/// a later one.
const SELECTIONS: &str = "
WITH matched AS MATERIALIZED (
  SELECT
    attempt.thread_id AS thread_id,
    attempt.run_id AS run_id,
    attempt.attempt_id AS attempt_id,
    json_extract(attempt.payload_json, '$.nativeThreadId') AS native_thread_id,
    json_extract(turn.payload_json, '$.nativeTurnRef.nativeId') AS native_turn_id
  FROM orchestration_v2_projection_provider_turns AS turn
  LEFT JOIN orchestration_v2_projection_run_attempts AS attempt
    ON attempt.attempt_id = turn.run_attempt_id
    AND attempt.thread_id = turn.thread_id
    AND attempt.provider_thread_id = turn.provider_thread_id
  WHERE json_extract(turn.payload_json, '$.nativeTurnRef.driver') = 'codex'
    AND json_extract(turn.payload_json, '$.nativeTurnRef.nativeId') IN (
      SELECT value FROM json_each(?1)
    )
),
matched_streams AS MATERIALIZED (
  SELECT DISTINCT thread_id
  FROM matched
  WHERE thread_id IS NOT NULL
),
first_running_selections AS MATERIALIZED (
  SELECT thread_id, run_id, attempt_id, selection_json
  FROM (
    SELECT
      event.stream_id AS thread_id,
      json_extract(event.payload_json, '$.id') AS run_id,
      json_extract(event.payload_json, '$.activeAttemptId') AS attempt_id,
      json_extract(event.payload_json, '$.modelSelection') AS selection_json,
      ROW_NUMBER() OVER (
        PARTITION BY
          event.stream_id,
          json_extract(event.payload_json, '$.id'),
          json_extract(event.payload_json, '$.activeAttemptId')
        ORDER BY event.sequence ASC
      ) AS rn
    FROM matched_streams
    CROSS JOIN orchestration_events AS event
      INDEXED BY orchestration_events_v2_run_updated_idx
    WHERE event.aggregate_kind = 'thread'
      AND event.stream_id = matched_streams.thread_id
      AND event.application_event_version = 2
      AND event.event_type = 'run.updated'
      AND json_extract(event.payload_json, '$.status') = 'running'
      AND json_extract(event.payload_json, '$.activeAttemptId') IN (
        SELECT attempt_id FROM matched WHERE attempt_id IS NOT NULL
      )
  )
  WHERE rn = 1
)
SELECT
  matched.native_thread_id,
  matched.native_turn_id,
  first_running_selections.selection_json
FROM matched
LEFT JOIN first_running_selections
  ON first_running_selections.thread_id = matched.thread_id
  AND first_running_selections.run_id = matched.run_id
  AND first_running_selections.attempt_id = matched.attempt_id";

/// The native thread and the selection of a turn.
type Asked = (Option<String>, Option<String>);

#[derive(thiserror::Error, Debug)]
enum Unread {
    #[error(transparent)]
    Store(#[from] Error),
    #[error(transparent)]
    Sql(#[from] rusqlite::Error),
}

/// By native turn; `None` for one that two turns here go by.
fn selections(
    database: &Connection,
    turns: &str,
) -> Result<HashMap<String, Option<Asked>>, Unread> {
    let mut statement = database.prepare(SELECTIONS)?;
    let mut rows = statement.query([turns])?;
    let mut found: HashMap<String, Option<Asked>> = HashMap::new();
    while let Some(row) = rows.next()? {
        let turn: String = row.get(1)?;
        let asked: Asked = (row.get(0)?, row.get(2)?);
        found
            .entry(turn)
            .and_modify(|held| *held = None)
            .or_insert(Some(asked));
    }
    Ok(found)
}

/// The values a selection gives the option `name`.
fn values<'a>(options: &'a [Value], name: &'a str) -> impl Iterator<Item = &'a Value> + Clone {
    let named = options.iter().filter(move |option| option["id"] == name);
    named.map(|option| &option["value"])
}

/// The speed a selection asked for; `None` when it does not tell.
fn speed(selection: &str, model: &str) -> Option<Speed> {
    let selection: Value = serde_json::from_str(selection).ok()?;
    if selection["model"].as_str() != Some(model) || !selection["instanceId"].is_string() {
        return None;
    }
    let options = selection["options"]
        .as_array()
        .map_or(&[][..], Vec::as_slice);
    let tiers = values(options, "serviceTier");
    if tiers.clone().any(|value| !value.is_string()) {
        return None;
    }
    let tier = tiers.filter_map(Value::as_str).next();
    let fast_mode = values(options, "fastMode").find_map(Value::as_bool);
    match tier.or((fast_mode == Some(true)).then_some("fast")) {
        Some("fast" | "priority") => Some(Speed::Fast),
        Some("ultrafast") => Some(Speed::Ultrafast),
        None | Some("default" | "standard") => Some(Speed::Standard),
        Some(_) => None,
    }
}

/// The speeds of the turns that this server's history tells. None of them when
/// it cannot be read.
pub(crate) async fn resolve(store: &Store, asked: HashSet<Turn>) -> HashMap<Turn, Speed> {
    let turns: HashSet<&str> = asked.iter().map(|asked| &*asked.turn).collect();
    let Ok(turns) = serde_json::to_string(&turns) else {
        return HashMap::new();
    };
    let found = store
        .read(move |database| selections(database, &turns))
        .await;
    let found = match found {
        Ok(found) => found,
        Err(error) => {
            tracing::warn!(%error, "the speeds of earlier Codex turns are not read");
            return HashMap::new();
        }
    };
    asked
        .into_iter()
        .filter_map(|asked| {
            let (thread, selection) = found.get(&*asked.turn)?.as_ref()?;
            if thread.as_deref() != Some(&*asked.session) {
                return None;
            }
            let speed = speed(selection.as_deref()?, &asked.model)?;
            Some((asked, speed))
        })
        .collect()
}
