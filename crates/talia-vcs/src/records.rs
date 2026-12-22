//! What the database says about who works where.

use std::collections::HashMap;

use serde::Deserialize;
use talia_store::rusqlite::{self, Row};
use talia_store::{FromRow, Json, Query, Store};

/// A thread with a run that works, archived ones too.
#[derive(Clone, Debug)]
pub(crate) struct ActiveThread {
    pub thread_id: String,
    pub title: String,
    pub project_id: String,
    pub worktree_path: Option<String>,
}

impl FromRow for ActiveThread {
    fn from_row(row: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            thread_id: row.get(0)?,
            title: row.get(1)?,
            project_id: row.get(2)?,
            worktree_path: row.get(3)?,
        })
    }
}

#[derive(Clone, Debug)]
pub(crate) struct ProjectPlace {
    pub project_id: String,
    pub workspace_root: String,
    pub tracked_folders: Vec<String>,
}

#[derive(Deserialize)]
struct TrackedFolder {
    path: String,
}

impl FromRow for ProjectPlace {
    fn from_row(row: &Row<'_>) -> rusqlite::Result<Self> {
        let tracked: Option<Json<Vec<TrackedFolder>>> = row.get(2)?;
        Ok(Self {
            project_id: row.get(0)?,
            workspace_root: row.get(1)?,
            tracked_folders: tracked
                .map(|Json(folders)| folders.into_iter().map(|folder| folder.path).collect())
                .unwrap_or_default(),
        })
    }
}

/// The shells whose `activityRunStatus` is set (`v2/ProjectionStore.ts`): a run
/// of the server that only shortens the context does not count.
const ACTIVE_THREADS: &str = "\
SELECT t.thread_id,
       json_extract(t.payload_json, '$.title'),
       json_extract(t.payload_json, '$.projectId'),
       json_extract(t.payload_json, '$.worktreePath')
FROM orchestration_v2_projection_threads t
WHERE t.deleted_at IS NULL AND EXISTS (
  SELECT 1 FROM orchestration_v2_projection_runs r
  WHERE r.thread_id = t.thread_id
    AND r.status IN ('preparing', 'starting', 'running', 'waiting')
    AND NOT (
      EXISTS (
        SELECT 1 FROM orchestration_v2_projection_messages prompt
        WHERE prompt.message_id = json_extract(r.payload_json, '$.userMessageId')
          AND prompt.role = 'user'
          AND lower(trim(json_extract(prompt.payload_json, '$.text'),
            char(9, 10, 11, 12, 13, 32, 160, 5760, 8192, 8193, 8194, 8195, 8196, 8197, 8198, 8199,
              8200, 8201, 8202, 8232, 8233, 8239, 8287, 12288, 65279))) = '/compact'
          AND coalesce(json_array_length(prompt.payload_json, '$.attachments'), 0) = 0
          AND (
            json_extract(prompt.payload_json, '$.idleCompaction') IS NOT NULL
            OR (json_extract(prompt.payload_json, '$.createdBy') = 'agent'
              AND json_extract(prompt.payload_json, '$.creationSource') = 'server')
          )
      )
      AND NOT EXISTS (
        SELECT 1 FROM orchestration_v2_projection_turn_items compaction
        WHERE compaction.thread_id = r.thread_id AND compaction.run_id = r.run_id
          AND compaction.type = 'compaction' AND compaction.status = 'failed'
      )
    )
)
ORDER BY t.archived_at IS NOT NULL, t.updated_at, t.thread_id";

pub(crate) async fn active_threads(store: &Store) -> talia_store::Result<Vec<ActiveThread>> {
    store.read(|conn| conn.all(ACTIVE_THREADS, [])).await
}

/// Every project that was not deleted, by id.
pub(crate) async fn projects(store: &Store) -> talia_store::Result<HashMap<String, ProjectPlace>> {
    let projects: Vec<ProjectPlace> = store
        .read(|conn| {
            conn.all(
                "SELECT project_id, workspace_root, tracked_folders_json \
                 FROM projection_projects WHERE deleted_at IS NULL",
                [],
            )
        })
        .await?;
    let by_id = projects
        .into_iter()
        .map(|project| (project.project_id.clone(), project));
    Ok(by_id.collect())
}

/// The oldest active project in exactly this folder.
pub(crate) async fn project_at(
    store: &Store,
    workspace_root: &str,
) -> talia_store::Result<Option<ProjectPlace>> {
    let root = workspace_root.to_owned();
    store
        .read(move |conn| {
            conn.first(
                "SELECT project_id, workspace_root, tracked_folders_json \
                 FROM projection_projects WHERE deleted_at IS NULL AND workspace_root = ?1 \
                 ORDER BY created_at ASC, project_id ASC LIMIT 1",
                [root],
            )
        })
        .await
}
