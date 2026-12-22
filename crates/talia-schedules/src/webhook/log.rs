//! The delivery log: what each request on a task's URL brought and what became
//! of it, with its credentials redacted, a bounded number of rows of each kind.

use serde_json::{Map, Value};
use talia_contracts_rpc::{ScheduledTaskWebhookDelivery, ScheduledTaskWebhookDeliverySummary};
use talia_store::rusqlite::{self, Connection, Row, params};
use talia_store::{FromRow, Query as _};

use super::template::{Request, redact_headers, redact_query};
use crate::error::{Failure, TaskError};

const BODY_LIMIT: usize = 64 * 1024;
/// UTF-16 units.
const PROMPT_LIMIT: usize = 64 * 1024;
pub(crate) const PROMPT_TOO_LONG: &str = "The filled-in prompt is too long.";

/// The outcomes a client that predates the others knows.
const OLD_OUTCOMES: [&str; 6] = [
    "accepted",
    "dispatch_failed",
    "rejected_signature",
    "disabled",
    "rate_limited",
    "expired",
];

/// A request as the log keeps it.
pub(crate) struct Received {
    pub request: Request,
    /// The length of the body as it came.
    pub bytes: usize,
    /// Its first 64 KiB as text.
    pub logged_body: String,
}

impl Received {
    pub(crate) fn new(mut request: Request, body: &[u8]) -> Self {
        request.body_text = decode(body);
        let logged_body = if body.len() > BODY_LIMIT {
            let head = &body[..BODY_LIMIT];
            // A character the limit split is left out, not shown as broken.
            let whole = match std::str::from_utf8(head) {
                Err(error) if error.error_len().is_none() => &head[..error.valid_up_to()],
                _ => head,
            };
            decode(whole)
        } else {
            request.body_text.clone()
        };
        Self {
            request,
            bytes: body.len(),
            logged_body,
        }
    }

    fn headers_json(&self) -> String {
        talia_json::stringify(&Value::Object(redact_headers(&self.request.headers)))
    }
}

/// `new TextDecoder().decode`, which drops a byte order mark.
fn decode(bytes: &[u8]) -> String {
    let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    String::from_utf8_lossy(bytes).into_owned()
}

fn logged_prompt(prompt: &str) -> &str {
    let mut units = 0;
    let end = prompt.char_indices().find(|(_, c)| {
        units += c.len_utf16();
        units > PROMPT_LIMIT
    });
    &prompt[..end.map_or(prompt.len(), |(at, _)| at)]
}

/// Requests that were turned away keep their own rows, so they never push out
/// the history of runs.
#[derive(Clone, Copy)]
enum Bucket {
    Main,
    Filtered,
    Dedupe,
}

impl Bucket {
    fn of(outcome: &str, error: Option<&str>) -> Self {
        match outcome {
            "filtered" => Self::Filtered,
            "duplicate" | "coalesced" | "rate_limited" => Self::Dedupe,
            _ if error == Some(PROMPT_TOO_LONG) => Self::Dedupe,
            _ => Self::Main,
        }
    }
}

fn prune(conn: &Connection, task_id: &str, bucket: Bucket) -> talia_store::Result<()> {
    let (word, keep) = match bucket {
        Bucket::Main => ("main", 50),
        Bucket::Filtered => ("filtered", 20),
        Bucket::Dedupe => ("dedupe", 20),
    };
    const ROW: &str = "CASE WHEN outcome = 'filtered' THEN 'filtered'
        WHEN outcome IN ('duplicate', 'coalesced', 'rate_limited')
          OR error = 'The filled-in prompt is too long.' THEN 'dedupe'
        ELSE 'main' END";
    conn.run(
        &format!(
            "DELETE FROM scheduled_task_webhook_deliveries
             WHERE task_id = ?1 AND {ROW} = ?2
               AND delivery_id NOT IN (
                 SELECT delivery_id FROM scheduled_task_webhook_deliveries
                 WHERE task_id = ?1 AND {ROW} = ?2
                 ORDER BY received_at DESC, rowid DESC
                 LIMIT ?3
               )"
        ),
        params![task_id, word, keep],
    )?;
    Ok(())
}

/// One row to write.
pub(crate) struct Entry<'a> {
    pub id: &'a str,
    pub task_id: &'a str,
    pub received_at: &'a str,
    pub outcome: &'a str,
    pub verified: bool,
    pub missing: &'a [String],
    pub prompt: Option<&'a str>,
    pub error: Option<&'a str>,
}

/// Writes the row, unless the task is gone, and drops what its kind has too
/// many of.
pub(crate) fn record(
    conn: &Connection,
    received: &Received,
    entry: &Entry<'_>,
) -> Result<(), Failure> {
    let missing = talia_json::to_string(&entry.missing)
        .map_err(|_| TaskError::of(entry.task_id, "Could not record webhook delivery."))?;
    conn.run(
        "INSERT INTO scheduled_task_webhook_deliveries (
           delivery_id, task_id, received_at, method, query, headers_json, body,
           body_bytes, body_truncated, outcome, signature_verified,
           missing_fields_json, rendered_prompt, error
         )
         SELECT ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14
         WHERE EXISTS (SELECT 1 FROM scheduled_tasks WHERE task_id = ?2)
         ON CONFLICT (delivery_id) DO UPDATE SET
           outcome = excluded.outcome,
           signature_verified = excluded.signature_verified,
           missing_fields_json = excluded.missing_fields_json,
           rendered_prompt = excluded.rendered_prompt,
           error = excluded.error",
        params![
            entry.id,
            entry.task_id,
            entry.received_at,
            received.request.method,
            redact_query(&received.request.query),
            received.headers_json(),
            received.logged_body,
            i64::try_from(received.bytes).unwrap_or(i64::MAX),
            i64::from(received.bytes > BODY_LIMIT),
            entry.outcome,
            i64::from(entry.verified),
            missing,
            entry.prompt.map(logged_prompt),
            entry.error,
        ],
    )?;
    let bucket = Bucket::of(entry.outcome, entry.error);
    Ok(prune(conn, entry.task_id, bucket)?)
}

struct TaskId(String);

impl FromRow for TaskId {
    fn from_row(row: &Row<'_>) -> rusqlite::Result<Self> {
        row.get(0).map(Self)
    }
}

pub(crate) fn mark_failed(
    conn: &Connection,
    delivery_id: &str,
    message: &str,
) -> talia_store::Result<()> {
    let updated: Option<TaskId> = conn.first(
        "UPDATE scheduled_task_webhook_deliveries
         SET outcome = 'dispatch_failed', error = ?2
         WHERE delivery_id = ?1
         RETURNING task_id",
        params![delivery_id, message],
    )?;
    if let Some(task) = updated {
        prune(conn, &task.0, Bucket::of("dispatch_failed", Some(message)))?;
    }
    Ok(())
}

/// A held delivery now shows the request that replaced its first one.
pub(crate) fn replace_request(
    conn: &Connection,
    delivery_id: &str,
    received: &Received,
) -> talia_store::Result<()> {
    conn.run(
        "UPDATE scheduled_task_webhook_deliveries SET
           method = ?2, query = ?3, headers_json = ?4, body = ?5,
           body_bytes = ?6, body_truncated = ?7
         WHERE delivery_id = ?1",
        params![
            delivery_id,
            received.request.method,
            redact_query(&received.request.query),
            received.headers_json(),
            received.logged_body,
            i64::try_from(received.bytes).unwrap_or(i64::MAX),
            i64::from(received.bytes > BODY_LIMIT),
        ],
    )?;
    Ok(())
}

/// The delivery is sent after its window: it shows the prompt it was sent with.
pub(crate) fn sent(
    conn: &Connection,
    delivery_id: &str,
    prompt: &str,
    missing: &str,
) -> talia_store::Result<()> {
    conn.run(
        "UPDATE scheduled_task_webhook_deliveries
         SET outcome = 'accepted', error = NULL, rendered_prompt = ?2, missing_fields_json = ?3
         WHERE delivery_id = ?1",
        params![delivery_id, logged_prompt(prompt), missing],
    )?;
    Ok(())
}

/// A stored row, as the JSON of upstream's delivery.
struct Delivery {
    summary: Map<String, Value>,
    detail: Map<String, Value>,
    outcome: String,
}

impl FromRow for Delivery {
    fn from_row(row: &Row<'_>) -> rusqlite::Result<Self> {
        let parsed = |column: &str| -> rusqlite::Result<Option<Value>> {
            Ok(talia_json::parse(&row.get::<_, String>(column)?).ok())
        };
        let headers = parsed("headers_json")?.unwrap_or_else(|| Map::new().into());
        let outcome: String = row.get("outcome")?;
        let pending: i64 = row.get("pending_window")?;
        let mut summary = Map::new();
        let mut set = |key: &str, value: Value| summary.insert(key.to_owned(), value);
        set("id", row.get::<_, String>("delivery_id")?.into());
        set("taskId", row.get::<_, String>("task_id")?.into());
        set("receivedAt", row.get::<_, String>("received_at")?.into());
        set("method", row.get::<_, String>("method")?.into());
        set("contentType", headers["content-type"].clone());
        set("bodyBytes", row.get::<_, i64>("body_bytes")?.into());
        set("outcome", outcome.as_str().into());
        set(
            "signatureVerified",
            (row.get::<_, i64>("signature_verified")? == 1).into(),
        );
        set(
            "pendingWindow",
            (outcome == "accepted" && pending == 1).into(),
        );
        set(
            "missingFields",
            parsed("missing_fields_json")?.unwrap_or_else(|| Vec::<Value>::new().into()),
        );
        set("error", row.get::<_, Option<String>>("error")?.into());
        let mut detail = Map::new();
        // Only the detail's statement selects the rest.
        if let Ok(query) = row.get::<_, String>("query") {
            detail.insert("query".into(), query.into());
            detail.insert("headers".into(), headers);
            detail.insert("body".into(), row.get::<_, String>("body")?.into());
            let truncated: i64 = row.get("body_truncated")?;
            detail.insert("bodyTruncated".into(), (truncated == 1).into());
            let prompt: Option<String> = row.get("rendered_prompt")?;
            detail.insert("renderedPrompt".into(), prompt.into());
        }
        Ok(Self {
            summary,
            detail,
            outcome,
        })
    }
}

fn known(outcome: &str, any: bool) -> bool {
    any || OLD_OUTCOMES.contains(&outcome)
}

/// Newest first. A client that does not ask for any outcome is given those it
/// knows.
pub(crate) fn list(
    conn: &Connection,
    task_id: &str,
    any: bool,
) -> Result<Vec<ScheduledTaskWebhookDeliverySummary>, Failure> {
    let rows: Vec<Delivery> = conn.all(
        "SELECT
           d.delivery_id, d.task_id, d.received_at, d.method, d.headers_json,
           d.body_bytes, d.outcome, d.signature_verified, d.missing_fields_json, d.error,
           EXISTS (SELECT 1 FROM scheduled_task_webhook_pending p
             WHERE p.delivery_id = d.delivery_id AND p.state IN ('pending', 'dispatching'))
             AS pending_window
         FROM scheduled_task_webhook_deliveries d WHERE task_id = ?
         ORDER BY received_at DESC, rowid DESC",
        [task_id],
    )?;
    rows.into_iter()
        .filter(|row| known(&row.outcome, any))
        .map(|row| {
            serde_json::from_value(row.summary.into())
                .map_err(|_| TaskError::of(task_id, "Could not list webhook deliveries.").into())
        })
        .collect()
}

pub(crate) fn get(
    conn: &Connection,
    task_id: &str,
    delivery_id: &str,
    any: bool,
) -> Result<ScheduledTaskWebhookDelivery, Failure> {
    let row: Option<Delivery> = conn.first(
        "SELECT d.*, EXISTS (SELECT 1 FROM scheduled_task_webhook_pending p
           WHERE p.delivery_id = d.delivery_id AND p.state IN ('pending', 'dispatching'))
           AS pending_window
         FROM scheduled_task_webhook_deliveries d WHERE task_id = ?1 AND delivery_id = ?2",
        [task_id, delivery_id],
    )?;
    let Some(mut row) = row.filter(|row| known(&row.outcome, any)) else {
        return Err(TaskError::of(task_id, "Webhook delivery not found.").into());
    };
    row.summary.append(&mut row.detail);
    serde_json::from_value(row.summary.into())
        .map_err(|_| TaskError::of(task_id, "Could not load webhook delivery.").into())
}
