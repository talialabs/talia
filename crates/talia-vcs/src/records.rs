//! What the database says about who works where.

use std::collections::HashMap;

use serde::Deserialize;
use talia_contracts::{ProjectScript, ProjectTrackedFolder};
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
    pub title: String,
    pub workspace_root: String,
    pub tracked_folders: Vec<String>,
    pub scripts: Vec<ProjectScript>,
}

#[derive(Deserialize)]
struct TrackedFolder {
    path: String,
}

impl FromRow for ProjectPlace {
    fn from_row(row: &Row<'_>) -> rusqlite::Result<Self> {
        let tracked: Option<Json<Vec<TrackedFolder>>> = row.get(2)?;
        let scripts: Option<Json<_>> = row.get(4)?;
        Ok(Self {
            project_id: row.get(0)?,
            workspace_root: row.get(1)?,
            title: row.get(3)?,
            tracked_folders: tracked
                .map(|Json(folders)| folders.into_iter().map(|folder| folder.path).collect())
                .unwrap_or_default(),
            scripts: scripts.map(|Json(scripts)| scripts).unwrap_or_default(),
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
                "SELECT project_id, workspace_root, tracked_folders_json, title, scripts_json \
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

/// `None` when it was deleted.
pub(crate) async fn project(store: &Store, id: &str) -> talia_store::Result<Option<ProjectPlace>> {
    let id = id.to_owned();
    store
        .read(move |conn| {
            conn.first(
                "SELECT project_id, workspace_root, tracked_folders_json, title, scripts_json \
                 FROM projection_projects WHERE deleted_at IS NULL AND project_id = ?1",
                [id],
            )
        })
        .await
}

/// The folder of a project, deleted ones included: their threads can go on.
pub(crate) async fn folder_of_project(
    store: &Store,
    id: &str,
) -> talia_store::Result<Option<String>> {
    struct Folder(String);
    impl FromRow for Folder {
        fn from_row(row: &Row<'_>) -> rusqlite::Result<Self> {
            row.get(0).map(Self)
        }
    }
    let id = id.to_owned();
    let found: Option<Folder> = store
        .read(move |conn| {
            conn.first(
                "SELECT workspace_root FROM projection_projects WHERE project_id = ?1",
                [id],
            )
        })
        .await?;
    Ok(found.map(|Folder(folder)| folder))
}

/// The project of a thread with a branch that works in the folder.
pub(crate) async fn project_of_worktree(
    store: &Store,
    path: &str,
) -> talia_store::Result<Option<String>> {
    struct Project(String);
    impl FromRow for Project {
        fn from_row(row: &Row<'_>) -> rusqlite::Result<Self> {
            row.get(0).map(Self)
        }
    }
    let path = path.to_owned();
    let found: Option<Project> = store
        .read(move |conn| {
            conn.first(
                "SELECT json_extract(payload_json, '$.projectId')
                 FROM orchestration_v2_projection_threads
                 WHERE deleted_at IS NULL
                   AND CASE WHEN json_valid(payload_json) THEN
                     json_extract(payload_json, '$.worktreePath') = ?1
                     AND json_extract(payload_json, '$.branch') IS NOT NULL END
                 LIMIT 1",
                [path],
            )
        })
        .await?;
    Ok(found.map(|Project(project)| project))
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
                "SELECT project_id, workspace_root, tracked_folders_json, title, scripts_json \
                 FROM projection_projects WHERE deleted_at IS NULL AND workspace_root = ?1 \
                 ORDER BY created_at ASC, project_id ASC LIMIT 1",
                [root],
            )
        })
        .await
}

/// The folders a project lists beside its own. `None` without such a project,
/// deleted ones included as upstream does.
pub(crate) async fn tracked_folders(
    store: &Store,
    project_id: &str,
) -> talia_store::Result<Option<Vec<ProjectTrackedFolder>>> {
    struct Tracked(Vec<ProjectTrackedFolder>);
    impl FromRow for Tracked {
        fn from_row(row: &Row<'_>) -> rusqlite::Result<Self> {
            let folders: Option<Json<_>> = row.get(0)?;
            Ok(Self(
                folders.map(|Json(folders)| folders).unwrap_or_default(),
            ))
        }
    }
    let id = project_id.to_owned();
    let found: Option<Tracked> = store
        .read(move |conn| {
            conn.first(
                "SELECT tracked_folders_json FROM projection_projects WHERE project_id = ?1",
                [id],
            )
        })
        .await?;
    Ok(found.map(|Tracked(folders)| folders))
}

/// The worktree, branch and project of a thread that was not deleted.
pub(crate) async fn thread_place(
    store: &Store,
    thread_id: &str,
) -> talia_store::Result<Option<ThreadPlace>> {
    let id = thread_id.to_owned();
    store
        .read(move |conn| {
            conn.first(
                "SELECT json_extract(payload_json, '$.worktreePath'), \
                        json_extract(payload_json, '$.branch'), project_id \
                 FROM orchestration_v2_projection_threads \
                 WHERE deleted_at IS NULL AND thread_id = ?1",
                [id],
            )
        })
        .await
}

pub(crate) struct ThreadPlace {
    pub worktree: Option<String>,
    pub branch: Option<String>,
    pub project_id: String,
}

impl FromRow for ThreadPlace {
    fn from_row(row: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            worktree: row.get(0)?,
            branch: row.get(1)?,
            project_id: row.get(2)?,
        })
    }
}

/// Every thread that has a worktree, archived ones too, with its path
/// (`getThreadWorktreePaths`).
pub(crate) async fn worktrees(store: &Store) -> talia_store::Result<Vec<(String, String)>> {
    struct Bound(String, String);
    impl FromRow for Bound {
        fn from_row(row: &Row<'_>) -> rusqlite::Result<Self> {
            Ok(Self(row.get(0)?, row.get(1)?))
        }
    }
    let bound: Vec<Bound> = store
        .read(|conn| {
            conn.all(
                "SELECT thread_id,
                   CASE WHEN json_valid(payload_json)
                     THEN json_extract(payload_json, '$.worktreePath') END AS worktree_path
                 FROM orchestration_v2_projection_threads
                 WHERE deleted_at IS NULL
                   AND CASE WHEN json_valid(payload_json)
                     THEN json_extract(payload_json, '$.worktreePath') END IS NOT NULL",
                [],
            )
        })
        .await?;
    Ok(bound
        .into_iter()
        .map(|Bound(thread, path)| (thread, path))
        .collect())
}

/// Whether the thread works in a folder made for a project of several
/// repositories (`TaskFolders.find`).
pub(crate) async fn is_task_folder(store: &Store, path: &str) -> talia_store::Result<bool> {
    struct Found(bool);
    impl FromRow for Found {
        fn from_row(row: &Row<'_>) -> rusqlite::Result<Self> {
            row.get(0).map(Self)
        }
    }
    let path = path.to_owned();
    let found: Option<Found> = store
        .read(move |conn| {
            conn.first(
                "SELECT EXISTS (SELECT 1 FROM task_folders
                   WHERE ?1 IN (root, real_root, project_path)
                      OR substr(?1, 1, length(root) + 1) = root || '/'
                      OR substr(?1, 1, length(real_root) + 1) = real_root || '/')",
                [path],
            )
        })
        .await?;
    Ok(found.is_some_and(|Found(found)| found))
}

/// Whether a thread that had a place at `root` or below came in through a link,
/// deleted ones too.
pub(crate) async fn is_linked_in(store: &Store, root: &str) -> talia_store::Result<bool> {
    struct Found(bool);
    impl FromRow for Found {
        fn from_row(row: &Row<'_>) -> rusqlite::Result<Self> {
            row.get(0).map(Self)
        }
    }
    let root = root.to_owned();
    let found: Option<Found> = store
        .read(move |conn| {
            conn.first(
                "SELECT EXISTS (SELECT 1 FROM orchestration_v2_projection_threads
                 WHERE json_valid(payload_json)
                   AND json_extract(payload_json, '$.linkOrigin') IS NOT NULL
                   AND (json_extract(payload_json, '$.worktreePath') = ?1
                     OR substr(json_extract(payload_json, '$.worktreePath'), 1, length(?1) + 1)
                       = ?1 || '/'))",
                [root],
            )
        })
        .await?;
    Ok(found.is_none_or(|Found(found)| found))
}

/// The worktree of every thread, deleted ones too.
pub(crate) async fn worktrees_ever(store: &Store) -> talia_store::Result<Vec<String>> {
    struct Bound(String);
    impl FromRow for Bound {
        fn from_row(row: &Row<'_>) -> rusqlite::Result<Self> {
            row.get(0).map(Self)
        }
    }
    let bound: Vec<Bound> = store
        .read(|conn| {
            conn.all(
                "SELECT DISTINCT json_extract(payload_json, '$.worktreePath')
                 FROM orchestration_v2_projection_threads
                 WHERE CASE WHEN json_valid(payload_json)
                   THEN json_extract(payload_json, '$.worktreePath') END IS NOT NULL",
                [],
            )
        })
        .await?;
    Ok(bound.into_iter().map(|Bound(path)| path).collect())
}
