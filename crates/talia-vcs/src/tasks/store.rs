//! The `task_folders` table (`TaskFolderStore.ts`).

use std::path::Path;

use talia_store::rusqlite::{self, Row, params};
use talia_store::{FromRow, Json, Query, Store};

use super::{Folder, Operation, TaskError, absolute};
use crate::restore::real_location;

impl FromRow for Folder {
    fn from_row(row: &Row<'_>) -> rusqlite::Result<Self> {
        let Json(repositories) = row.get(6)?;
        let base_branch: Option<String> = row.get(7)?;
        Ok(Self {
            root: row.get(0)?,
            project_id: row.get(1)?,
            project_root: row.get(2)?,
            anchor: row.get(3)?,
            project_path: row.get(4)?,
            project_is_worktree: row.get(5)?,
            repositories,
            base_branch: base_branch.filter(|branch| !branch.is_empty()),
        })
    }
}

fn unreadable(error: talia_store::Error) -> TaskError {
    TaskError {
        cause: Some(crate::error::defect("SqlError", &error)),
        ..TaskError::new(Operation::Read, "Could not read task folders.")
    }
}

/// The task folder that is, or contains, `target`.
pub(crate) async fn find_containing(
    store: &Store,
    target: &str,
) -> Result<Option<Folder>, TaskError> {
    if !Path::new(target).is_absolute() {
        return Ok(None);
    }
    let named = absolute(target);
    let real = real_location(&named).await;
    // Both spellings on both sides: a worktrees directory reached through a
    // link is stored as named and as resolved, and a caller may hold either.
    let candidates: Vec<String> = named
        .ancestors()
        .chain(real.ancestors())
        .map(|folder| folder.to_string_lossy().into_owned())
        .collect();
    let candidates = talia_json::to_string(&candidates).unwrap_or_default();
    store
        .read(move |conn| {
            conn.first(
                "SELECT root, project_id, project_root, anchor, project_path, project_is_worktree,
                        repositories_json, base_branch
                 FROM task_folders
                 WHERE root IN (SELECT value FROM json_each(?1))
                    OR real_root IN (SELECT value FROM json_each(?1))
                 ORDER BY length(root) DESC LIMIT 1",
                [candidates],
            )
        })
        .await
        .map_err(unreadable)
}

pub(crate) async fn put(store: &Store, folder: &Folder, now: String) -> Result<(), TaskError> {
    let repositories = talia_json::to_string(&folder.repositories).unwrap_or_default();
    let real = real_location(Path::new(&folder.root)).await;
    let real = real.to_string_lossy().into_owned();
    let folder = folder.clone();
    store
        .write(move |tx| {
            tx.execute(
                "INSERT INTO task_folders (
                   root, real_root, project_id, project_root, anchor, project_path,
                   project_is_worktree, repositories_json, base_branch, created_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
                 ON CONFLICT (root) DO UPDATE SET
                   real_root = excluded.real_root,
                   project_path = excluded.project_path,
                   project_is_worktree = excluded.project_is_worktree,
                   repositories_json = excluded.repositories_json,
                   base_branch = excluded.base_branch",
                params![
                    folder.root,
                    real,
                    folder.project_id,
                    folder.project_root,
                    folder.anchor,
                    folder.project_path,
                    folder.project_is_worktree,
                    repositories,
                    folder.base_branch,
                    now,
                ],
            )?;
            Ok::<_, talia_store::Error>(())
        })
        .await
        .map_err(unreadable)
}

/// Forgets the record; the folder is not touched.
pub(crate) async fn forget(store: &Store, root: &str) -> Result<(), TaskError> {
    let root = root.to_owned();
    store
        .write(move |tx| {
            tx.execute("DELETE FROM task_folders WHERE root = ?1", [root])?;
            Ok::<_, talia_store::Error>(())
        })
        .await
        .map_err(unreadable)
}
