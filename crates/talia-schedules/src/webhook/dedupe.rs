//! A sender's retry runs nothing twice, and a burst about one thing runs once
//! (`webhookDedupe.ts`). The keys are hashes of what a template reads from the
//! request.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use sha2::{Digest as _, Sha256};
use talia_contracts_rpc::{
    ScheduledTask, ScheduledTaskSchedule, ScheduledTaskScheduleWebhookDedupe,
};
use talia_prims::DateTimeUtc;
use talia_store::rusqlite::{self, Connection, Row, params};
use talia_store::{FromRow, Query as _};

use super::template::{Request, render};
use crate::error::TaskError;

const REMEMBERED: i64 = 7 * 24 * 60 * 60 * 1000;
const DEFAULT_WINDOW_SECONDS: i64 = 120;

/// The request of a held delivery, as its row holds it.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Held {
    method: String,
    path: String,
    query: String,
    headers: Map<String, Value>,
    body_text: String,
}

impl Held {
    fn of(request: &Request) -> Self {
        let headers = request.headers.iter();
        Self {
            method: request.method.clone(),
            path: request.path.clone(),
            query: request.query.clone(),
            headers: headers
                .map(|(name, value)| (name.clone(), value.clone().into()))
                .collect(),
            body_text: request.body_text.clone(),
        }
    }

    pub(crate) fn request(self) -> Request {
        let headers = self.headers.into_iter();
        Request {
            method: self.method,
            path: self.path,
            query: self.query,
            headers: headers
                .filter_map(|(name, value)| Some((name, value.as_str()?.to_owned())))
                .collect(),
            body_text: self.body_text,
        }
    }
}

fn settings(task: &ScheduledTask) -> Option<&ScheduledTaskScheduleWebhookDedupe> {
    match &task.schedule {
        ScheduledTaskSchedule::Webhook(webhook) => webhook.dedupe.as_ref().and_then(Option::as_ref),
        _ => None,
    }
}

pub(crate) fn configured(task: &ScheduledTask) -> bool {
    settings(task).is_some()
}

/// Empty when the template is not set or the request lacks what it names.
fn key(template: Option<&Option<String>>, request: &Request) -> String {
    let Some(Some(template)) = template else {
        return String::new();
    };
    let rendered = render(template, request, "", true);
    if !rendered.missing.is_empty() || rendered.prompt.is_empty() || rendered.cut {
        return String::new();
    }
    let digest = Sha256::digest(rendered.prompt.as_bytes());
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn replayed(conn: &Connection, task_id: &str, key: &str, now: i64) -> talia_store::Result<bool> {
    if key.is_empty() {
        return Ok(false);
    }
    let found: Option<Text> = conn.first(
        "SELECT replay_key FROM scheduled_task_webhook_replay_keys
         WHERE task_id = ?1 AND replay_key = ?2 AND expires_at > ?3",
        params![task_id, key, now],
    )?;
    Ok(found.is_some())
}

fn claim(
    conn: &Connection,
    task_id: &str,
    key: &str,
    delivery_id: &str,
    now: i64,
) -> talia_store::Result<()> {
    if key.is_empty() {
        return Ok(());
    }
    conn.run(
        "DELETE FROM scheduled_task_webhook_replay_keys WHERE expires_at <= ?",
        [now],
    )?;
    conn.run(
        "INSERT INTO scheduled_task_webhook_replay_keys (task_id, replay_key, delivery_id, expires_at)
         VALUES (?1, ?2, ?3, ?4)",
        params![task_id, key, delivery_id, now + REMEMBERED],
    )?;
    Ok(())
}

/// How the id of a delivery begins that the account service passed on.
const RELAYED: &str = "delivery:relay:";
/// Longer than the service holds a request.
const RELAYED_REMEMBERED: i64 = 48 * 60 * 60 * 1000;

pub(crate) fn relayed_id(id: &str) -> String {
    format!("{RELAYED}{id}")
}

/// Whether this delivery of the account service has come to something before.
/// Not from the log, which is trimmed.
pub(crate) fn is_known(conn: &Connection, delivery_id: &str) -> talia_store::Result<bool> {
    let Some(id) = delivery_id.strip_prefix(RELAYED) else {
        return Ok(false);
    };
    let found: Option<Text> = conn.first(
        "SELECT relay_delivery_id FROM scheduled_task_webhook_relay_deliveries
         WHERE relay_delivery_id = ?",
        [id],
    )?;
    Ok(found.is_some())
}

/// Remembers a delivery of the account service, in the transaction that decides
/// what becomes of it: the service sends it again when it hears no answer.
pub(crate) fn remember(
    conn: &Connection,
    task_id: &str,
    delivery_id: &str,
    now: DateTimeUtc,
) -> talia_store::Result<()> {
    let Some(id) = delivery_id.strip_prefix(RELAYED) else {
        return Ok(());
    };
    conn.run(
        "INSERT INTO scheduled_task_webhook_relay_deliveries (relay_delivery_id, task_id, seen_at)
         VALUES (?1, ?2, ?3) ON CONFLICT (relay_delivery_id) DO NOTHING",
        params![id, task_id, now.format_iso()],
    )?;
    if let Some(past) = now.checked_add_millis(-RELAYED_REMEMBERED) {
        conn.run(
            "DELETE FROM scheduled_task_webhook_relay_deliveries WHERE seen_at < ?",
            [past.format_iso()],
        )?;
    }
    Ok(())
}

/// A delivery that did not start gives its key back, so a retry runs, and is
/// not remembered; nor are those that joined its window.
pub(crate) fn release(conn: &Connection, delivery_id: &str) -> talia_store::Result<()> {
    conn.run(
        "DELETE FROM scheduled_task_webhook_replay_keys WHERE delivery_id = ?",
        [delivery_id],
    )?;
    conn.run(
        "DELETE FROM scheduled_task_webhook_relay_deliveries WHERE relay_delivery_id IN (
           SELECT substr(id, length(?2) + 1) FROM (
             SELECT ?1 AS id UNION ALL
             SELECT value FROM scheduled_task_webhook_pending, json_each(delivery_ids_json)
             WHERE delivery_id = ?1
           ) WHERE id LIKE ?2 || '%'
         )",
        params![delivery_id, RELAYED],
    )?;
    Ok(())
}

pub(crate) struct Text(pub String);

impl FromRow for Text {
    fn from_row(row: &Row<'_>) -> rusqlite::Result<Self> {
        row.get(0).map(Self)
    }
}

/// What a request with a key to coalesce by came to.
pub(crate) enum Window {
    /// There is nothing to hold it by: it runs at once.
    Run,
    Duplicate,
    /// It opened a window.
    Opened,
    /// It joined the window whose delivery this is.
    Joined(String),
}

/// Holds the request in its window, or says why not. `room` is asked before a
/// new window takes a place in the task's queue.
pub(crate) fn hold<E: From<talia_store::Error> + From<TaskError>>(
    conn: &Connection,
    task: &ScheduledTask,
    request: &Request,
    delivery_id: &str,
    now: i64,
    room: impl FnOnce() -> Result<(), E>,
) -> Result<Window, E> {
    let Some(settings) = settings(task) else {
        return Ok(Window::Run);
    };
    let task_id = task.id.as_str();
    let replay = key(settings.replay_key.as_ref(), request);
    if replayed(conn, task_id, &replay, now)? {
        return Ok(Window::Duplicate);
    }
    let coalesce = key(settings.coalesce_key.as_ref(), request);
    if coalesce.is_empty() {
        return Ok(Window::Run);
    }
    let open: Option<Text> = conn.first(
        "SELECT delivery_id FROM scheduled_task_webhook_pending
         WHERE task_id = ?1 AND coalesce_key = ?2 AND state = 'pending' AND due_at > ?3",
        params![task_id, coalesce, now],
    )?;
    if open.is_none() {
        room()?;
    }
    let owner = open.as_ref().map_or(delivery_id, |open| &open.0);
    claim(conn, task_id, &replay, owner, now)?;
    let held = talia_json::to_string(&Held::of(request)).map_err(|_| unsaved())?;
    if let Some(open) = open {
        conn.run(
            "UPDATE scheduled_task_webhook_pending SET request_json = ?1,
               delivery_ids_json = json_insert(delivery_ids_json, '$[#]', ?2)
             WHERE delivery_id = ?3",
            params![held, delivery_id, open.0],
        )?;
        return Ok(Window::Joined(open.0));
    }
    // A window whose time is up takes no more, sent or not.
    conn.run(
        "UPDATE scheduled_task_webhook_pending SET state = 'dispatching'
         WHERE task_id = ?1 AND coalesce_key = ?2 AND state = 'pending' AND due_at <= ?3",
        params![task_id, coalesce, now],
    )?;
    let seconds = settings
        .coalesce_window_seconds
        .flatten()
        .and_then(|seconds| i64::try_from(seconds).ok())
        .unwrap_or(DEFAULT_WINDOW_SECONDS);
    let snapshot = talia_json::to_string(task).map_err(|_| unsaved())?;
    conn.run(
        "INSERT INTO scheduled_task_webhook_pending
           (delivery_id, task_id, coalesce_key, due_at, task_json, request_json, delivery_ids_json)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, json_array(?1))",
        params![
            delivery_id,
            task_id,
            coalesce,
            now + seconds * 1000,
            snapshot,
            held,
        ],
    )?;
    Ok(Window::Opened)
}

/// Whether a request that runs at once is a sender's retry; if it is not, its
/// key is claimed once `admit` has let it in.
pub(crate) fn at_once<E: From<talia_store::Error>>(
    conn: &Connection,
    task: &ScheduledTask,
    request: &Request,
    delivery_id: &str,
    now: i64,
    admit: impl FnOnce() -> Result<(), E>,
) -> Result<bool, E> {
    let task_id = task.id.as_str();
    let replay = key(settings(task).and_then(|s| s.replay_key.as_ref()), request);
    if replayed(conn, task_id, &replay, now)? {
        return Ok(false);
    }
    admit()?;
    claim(conn, task_id, &replay, delivery_id, now)?;
    Ok(true)
}

fn unsaved() -> TaskError {
    TaskError::new("Could not persist webhook dedupe state.")
}
