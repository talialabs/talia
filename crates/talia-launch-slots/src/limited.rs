//! The limits that still hold when the server starts
//! (`getLimitRecoveryCandidates` with `activeLimitsOnly` in
//! `ProjectionStore.ts`). The statement is upstream's own, as
//! `tests/upstream/limited.mjs` wrote it down.

use talia_contracts::OrchestrationV2ProviderFailureClass as FailureClass;
use talia_kernel::StoredLimit;
use talia_model::{Thread, ThreadId, Timestamp, TurnItem};
use talia_store::rusqlite::{Connection, Error as Sqlite, Row, params};
use talia_store::{Error, Json};

const LIMITED: &str = include_str!("sql/limited.sql");

/// As [`limited`]. A record that is no JSON at all fails the whole statement;
/// then the server starts without these limits, and learns each again from the
/// first task that meets it.
///
/// # Errors
///
/// The database cannot be read.
pub fn limited_at_start(
    conn: &Connection,
    now: Timestamp,
) -> Result<Vec<(ThreadId, StoredLimit)>, Error> {
    match limited(conn, now) {
        Err(Error::Sqlite(Sqlite::SqliteFailure(_, Some(text)))) if text == "malformed JSON" => {
            tracing::warn!("a damaged record hides which usage limits still hold");
            Ok(Vec::new())
        }
        found => found,
    }
}

/// Each thread whose latest run ended at a limit, with that limit: one whose
/// reset is still to come, or one without a reset of the last seven days.
pub fn limited(conn: &Connection, now: Timestamp) -> Result<Vec<(ThreadId, StoredLimit)>, Error> {
    let mut statement = conn.prepare(LIMITED)?;
    let mut rows = statement.query(params![now.to_string()])?;
    let mut found = Vec::new();
    while let Some(row) = rows.next()? {
        match limit_of(row) {
            Ok(limit) => found.extend(limit),
            // One that cannot be read must not keep the server from starting
            // (upstream 3be75cfbc).
            Err(error) => {
                let run = row.get::<_, String>("run_id").ok();
                tracing::warn!(run, %error, "a thread at a usage limit cannot be read");
            }
        }
    }
    Ok(found)
}

/// Fails only for what the row holds: the database was read before.
fn limit_of(row: &Row<'_>) -> talia_store::rusqlite::Result<Option<(ThreadId, StoredLimit)>> {
    let Json(thread) = row.get::<_, Json<Thread>>("payload_json")?;
    let Json(item) = row.get::<_, Json<TurnItem>>("failure_payload_json")?;
    let session_error: Option<String> = row.get("last_error")?;
    let failure = match &item {
        TurnItem::Error(item) => Some(&item.failure),
        _ => None,
    };
    let summary = talia_rules::thread_error_summary(failure, session_error.as_deref());
    if summary.last_error_class != Some(FailureClass::UsageLimit) {
        return Ok(None);
    }
    let completed: Option<String> = row.get("completed_at")?;
    let completed = completed.and_then(|text| text.parse().ok());
    let limit = StoredLimit {
        instance: thread.provider_instance_id,
        model: row.get("run_model")?,
        reset_at: summary.usage_limit_reset_at.map(str::to_owned),
        at: completed.unwrap_or(thread.updated_at),
    };
    Ok(Some((thread.id, limit)))
}
