//! Effects as the outbox has them (`EffectOutbox.ts:591-661`).

use talia_kernel::{EffectRequest, EffectStatus, ReadError, StoredEffect, cause};
use talia_model::*;
use talia_store::rusqlite::{self, Connection};
use talia_store::{FromRow, Json};

use crate::error::Failure;
use crate::query::Sql;

const SELECT: &str = "SELECT effect_id, thread_id, payload_json, status, attempt_count, created_at
    FROM orchestration_v2_effect_outbox WHERE";

/// `listByCommandId`
pub(crate) fn of_command(
    conn: &Connection,
    command_id: &CommandId,
) -> Result<Vec<StoredEffect>, Failure> {
    let mut sql = Sql::new(SELECT);
    sql.push("command_id =")
        .bind(command_id.as_str())
        .push("ORDER BY created_at ASC, effect_id ASC");
    sql.rows::<Row>(conn)?.into_iter().map(stored).collect()
}

/// `get`
pub(crate) fn get(conn: &Connection, effect_id: &str) -> Result<Option<StoredEffect>, Failure> {
    let mut sql = Sql::new(SELECT);
    sql.push("effect_id =").bind(effect_id);
    sql.rows::<Row>(conn)?.pop().map(stored).transpose()
}

struct Row {
    id: String,
    thread_id: String,
    request: EffectRequest,
    status: String,
    attempts: u32,
    created_at: String,
}

impl FromRow for Row {
    fn from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            id: row.get(0)?,
            thread_id: row.get(1)?,
            request: row.get::<_, Json<EffectRequest>>(2)?.0,
            status: row.get(3)?,
            attempts: row.get(4)?,
            created_at: row.get(5)?,
        })
    }
}

fn stored(row: Row) -> Result<StoredEffect, Failure> {
    let status = match row.status.as_str() {
        "pending" => EffectStatus::Pending,
        "running" => EffectStatus::Running,
        "succeeded" => EffectStatus::Succeeded,
        "failed" => EffectStatus::Failed,
        "cancelled" => EffectStatus::Cancelled,
        _ => return Err(failed(UnknownStatus(row.status)).into()),
    };
    Ok(StoredEffect {
        id: row.id,
        thread_id: ThreadId::new(row.thread_id).map_err(failed)?,
        request: row.request,
        status,
        attempts: row.attempts,
        created_at: Timestamp::parse(&row.created_at).map_err(failed)?,
    })
}

fn failed(error: impl std::error::Error + Send + Sync + 'static) -> ReadError {
    ReadError::Failed {
        cause: cause(error),
    }
}

#[derive(Debug, thiserror::Error)]
#[error("an effect has the unknown status {0:?}")]
struct UnknownStatus(String);
