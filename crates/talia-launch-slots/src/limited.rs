//! The limits that still hold when the server starts
//! (`getLimitRecoveryCandidates` with `activeLimitsOnly` in
//! `ProjectionStore.ts`). The statement is upstream's own, as
//! `tests/upstream/limited.mjs` wrote it down.

use talia_contracts::OrchestrationV2ProviderFailureClass as FailureClass;
use talia_kernel::StoredLimit;
use talia_model::{Thread, ThreadId, Timestamp, TurnItem};
use talia_store::rusqlite::{Connection, params};
use talia_store::{Error, Json};

const LIMITED: &str = include_str!("sql/limited.sql");

/// Each thread whose latest run ended at a limit, with that limit: one whose
/// reset is still to come, or one without a reset of the last seven days.
pub fn limited(conn: &Connection, now: Timestamp) -> Result<Vec<(ThreadId, StoredLimit)>, Error> {
    let mut statement = conn.prepare(LIMITED)?;
    let mut rows = statement.query(params![now.to_string()])?;
    let mut found = Vec::new();
    while let Some(row) = rows.next()? {
        let thread = row.get::<_, Json<Thread>>("payload_json")?.0;
        let item = row.get::<_, Json<TurnItem>>("failure_payload_json")?.0;
        let session_error: Option<String> = row.get("last_error")?;
        let failure = match &item {
            TurnItem::Error(item) => Some(&item.failure),
            _ => None,
        };
        let summary = talia_rules::thread_error_summary(failure, session_error.as_deref());
        if summary.last_error_class != Some(FailureClass::UsageLimit) {
            continue;
        }
        let completed: Option<String> = row.get("completed_at")?;
        let completed = completed.and_then(|text| text.parse().ok());
        let limit = StoredLimit {
            instance: thread.provider_instance_id,
            model: row.get("run_model")?,
            reset_at: summary.usage_limit_reset_at.map(str::to_owned),
            at: completed.unwrap_or(thread.updated_at),
        };
        found.push((thread.id, limit));
    }
    Ok(found)
}
