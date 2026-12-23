//! The reports kept on this machine, for `talia feedback list`
//! (`FeedbackList.ts`): read straight from the database, which needs no server
//! and writes nothing.

use std::path::Path;
use std::time::Duration;

use serde_json::{Value, json};
use talia_store::rusqlite::{self, Connection, OpenFlags};

const LIMIT: i64 = 50;

#[derive(Debug, thiserror::Error)]
pub enum ListError {
    #[error(transparent)]
    Database(#[from] rusqlite::Error),
    #[error(transparent)]
    Trace(#[from] serde_json::Error),
}

/// The most recent reports in the database at `path`, newest first, as stored.
/// A database from before agent feedback has no table, and so no reports.
///
/// # Errors
///
/// The database or a report's trace cannot be read.
pub fn list(path: &Path) -> Result<Vec<Value>, ListError> {
    let database = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    database.busy_timeout(Duration::from_secs(5))?;
    let table =
        "SELECT COUNT(*) FROM sqlite_schema WHERE type = 'table' AND name = 'agent_feedback'";
    if database.query_row(table, [], |row| row.get::<_, i64>(0))? == 0 {
        return Ok(Vec::new());
    }
    let mut statement = database.prepare(
        "SELECT id, thread_id, created_at, kind, subject, expected, actual, workaround,
           user_requested, trace, source, sent
         FROM agent_feedback ORDER BY rowid DESC LIMIT ?1",
    )?;
    let mut rows = statement.query([LIMIT])?;
    let mut reports = Vec::new();
    while let Some(row) = rows.next()? {
        let text = |column: usize| row.get::<_, String>(column);
        let trace = row.get::<_, Option<String>>(9)?;
        let trace: Option<Value> = trace.as_deref().map(serde_json::from_str).transpose()?;
        reports.push(json!({
            "id": text(0)?,
            "threadId": row.get::<_, Option<String>>(1)?,
            "createdAt": text(2)?,
            "kind": text(3)?,
            "subject": text(4)?,
            "expected": text(5)?,
            "actual": text(6)?,
            "workaround": text(7)?,
            "userRequested": row.get::<_, i64>(8)? == 1,
            "trace": trace,
            "source": text(10)?,
            "sent": row.get::<_, i64>(11)? == 1,
        }));
    }
    Ok(reports)
}
