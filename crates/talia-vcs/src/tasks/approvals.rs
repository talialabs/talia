//! Which of a project's `worktreeLayout` commands a person approved, by the
//! hash of the exact text (`LayoutCommandApprovals.ts`, `…Writes.ts`). An
//! approval lets the server run that text, so only the client's own call
//! writes one.

use sha2::{Digest as _, Sha256};
use talia_store::rusqlite::{self, Row, params};
use talia_store::{FromRow, Query, Store};

use super::{Operation, TaskError};

fn hash(command: &str) -> String {
    Sha256::digest(command.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn unreadable(error: talia_store::Error) -> TaskError {
    TaskError {
        cause: Some(crate::error::defect("SqlError", &error)),
        ..TaskError::new(
            Operation::Approve,
            "Could not read the worktree layout command approvals.",
        )
    }
}

struct Hash(String);

impl FromRow for Hash {
    fn from_row(row: &Row<'_>) -> rusqlite::Result<Self> {
        row.get(0).map(Self)
    }
}

pub(crate) async fn is_approved(
    store: &Store,
    project_id: &str,
    kind: &'static str,
    command: &str,
) -> Result<bool, TaskError> {
    let project = project_id.to_owned();
    let approved: Option<Hash> = store
        .read(move |conn| {
            conn.first(
                "SELECT command_hash FROM layout_command_approvals
                 WHERE project_id = ?1 AND kind = ?2",
                params![project, kind],
            )
        })
        .await
        .map_err(unreadable)?;
    Ok(approved.is_some_and(|Hash(approved)| approved == hash(command)))
}

/// `command` is the text the person was shown; `None` withdraws the approval.
pub(super) async fn set(
    store: &Store,
    project_id: &str,
    kind: &'static str,
    command: Option<&str>,
    now: String,
) -> Result<(), TaskError> {
    let project = project_id.to_owned();
    let approved = command.map(hash);
    store
        .write(move |tx| {
            match approved {
                None => tx.execute(
                    "DELETE FROM layout_command_approvals WHERE project_id = ?1 AND kind = ?2",
                    params![project, kind],
                )?,
                Some(approved) => tx.execute(
                    "INSERT INTO layout_command_approvals
                       (project_id, kind, command_hash, approved_at)
                     VALUES (?1, ?2, ?3, ?4)
                     ON CONFLICT (project_id, kind) DO UPDATE SET
                       command_hash = excluded.command_hash,
                       approved_at = excluded.approved_at",
                    params![project, kind, approved, now],
                )?,
            };
            Ok::<_, talia_store::Error>(())
        })
        .await
        .map_err(unreadable)
}
