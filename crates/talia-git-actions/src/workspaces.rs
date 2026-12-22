//! The folders a client may read (`workspace/KnownWorkspaces.ts`): the server's
//! own, projects and their tracked folders, managed worktrees, and worktrees of
//! threads that git or the managed folders vouch for.

use std::collections::HashMap;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use serde::Deserialize;
use talia_git::{GitDriver, resolve_path};
use talia_kernel::SettingsReader;
use talia_store::rusqlite::{self, Row};
use talia_store::{FromRow, Json, Query, Store};

#[derive(Deserialize)]
struct TrackedFolder {
    path: String,
}

struct Project {
    id: String,
    workspace_root: String,
    tracked_folders: Vec<String>,
}

impl FromRow for Project {
    fn from_row(row: &Row<'_>) -> rusqlite::Result<Self> {
        let tracked: Option<Json<Vec<TrackedFolder>>> = row.get(2)?;
        Ok(Self {
            id: row.get(0)?,
            workspace_root: row.get(1)?,
            tracked_folders: tracked
                .map(|Json(folders)| folders.into_iter().map(|folder| folder.path).collect())
                .unwrap_or_default(),
        })
    }
}

struct ThreadWorktree {
    path: String,
    project_id: String,
}

impl FromRow for ThreadWorktree {
    fn from_row(row: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            path: row.get(0)?,
            project_id: row.get(1)?,
        })
    }
}

const PROJECTS: &str = "\
SELECT project_id, workspace_root, tracked_folders_json
FROM projection_projects WHERE deleted_at IS NULL";

const THREAD_WORKTREES: &str = "\
SELECT DISTINCT
  CASE WHEN json_valid(payload_json) THEN json_extract(payload_json, '$.worktreePath') END,
  project_id
FROM orchestration_v2_projection_threads
WHERE deleted_at IS NULL
  AND CASE WHEN json_valid(payload_json) THEN json_extract(payload_json, '$.worktreePath') END
    IS NOT NULL";

const THREAD_PROJECT: &str = "\
SELECT project_id FROM orchestration_v2_projection_threads
WHERE thread_id = ?1 AND deleted_at IS NULL";

const PROJECT_AT: &str = "\
SELECT project_id FROM projection_projects
WHERE workspace_root = ?1 AND deleted_at IS NULL LIMIT 1";

struct ProjectId(String);

impl FromRow for ProjectId {
    fn from_row(row: &Row<'_>) -> rusqlite::Result<Self> {
        row.get(0).map(Self)
    }
}

/// Nothing is kept from one request to the next.
#[derive(Clone)]
pub(crate) struct Workspaces {
    pub git: GitDriver,
    pub store: Store,
    pub settings: Arc<dyn SettingsReader>,
    /// Where new worktrees go unless the settings say otherwise.
    pub worktrees: PathBuf,
    pub home: PathBuf,
}

fn is_filesystem_root(path: &Path) -> bool {
    !path
        .components()
        .any(|part| matches!(part, Component::Normal(_)))
}

/// The real folder, or with `allow_missing` the path of one that is not there.
/// The root of the file system counts as no folder.
async fn resolve_root(value: &Path, allow_missing: bool) -> Option<PathBuf> {
    let resolved = resolve_path(value, "");
    let real = match tokio::fs::canonicalize(&resolved).await {
        Ok(real) => real,
        Err(error) if allow_missing && error.kind() == io::ErrorKind::NotFound => resolved,
        Err(_) => return None,
    };
    (!is_filesystem_root(&real)).then_some(real)
}

impl Workspaces {
    fn managed_directories(&self) -> Vec<PathBuf> {
        let settings = self.settings.current();
        let mut directories = vec![self.worktrees.clone()];
        let configured = std::iter::once(settings.worktrees_directory.as_str()).chain(
            settings
                .previous_worktrees_directories
                .iter()
                .map(|directory| directory.as_str()),
        );
        for setting in configured.filter(|setting| !setting.is_empty()) {
            let expanded = match setting {
                "~" => self.home.clone(),
                _ => match setting.strip_prefix("~/") {
                    Some(rest) => self.home.join(rest),
                    None => PathBuf::from(setting),
                },
            };
            if !expanded.is_absolute() {
                continue;
            }
            let directory = resolve_path(&expanded, "");
            if !is_filesystem_root(&directory) && !directories.contains(&directory) {
                directories.push(directory);
            }
        }
        directories
    }

    async fn is_project_worktree(
        &self,
        listed: &mut HashMap<String, Vec<PathBuf>>,
        project: &Project,
        real: &Path,
    ) -> bool {
        if !listed.contains_key(&project.id) {
            let root = Path::new(&project.workspace_root);
            let mut paths = Vec::new();
            for path in self.git.list_worktree_paths(root).await.unwrap_or_default() {
                paths.extend(resolve_root(&path, false).await);
            }
            listed.insert(project.id.clone(), paths);
        }
        listed
            .get(&project.id)
            .is_some_and(|paths| paths.iter().any(|path| path == real))
    }

    /// The project whose settings an action goes by (`projectSettingsFor`):
    /// the thread's, else the one named, else the one in this folder.
    pub async fn project_of(
        &self,
        thread: Option<String>,
        named: Option<String>,
        cwd: &str,
    ) -> Option<String> {
        let first = async |query: &'static str, value: String| {
            let found: Vec<ProjectId> = self
                .store
                .read(move |conn| conn.all(query, [value]))
                .await
                .unwrap_or_default();
            found.into_iter().next().map(|id| id.0)
        };
        if let Some(thread) = thread
            && let Some(project) = first(THREAD_PROJECT, thread).await
        {
            return Some(project);
        }
        match named {
            Some(named) => Some(named),
            None => first(PROJECT_AT, cwd.to_owned()).await,
        }
    }

    /// Takes a path without symlinks.
    pub async fn contains(&self, real: &Path) -> bool {
        let directories = self.managed_directories();
        for directory in &directories {
            if let Some(root) = resolve_root(directory, true).await
                && real.starts_with(root)
            {
                return true;
            }
        }
        let projects: Vec<Project> = self
            .store
            .read(|conn| conn.all(PROJECTS, []))
            .await
            .unwrap_or_default();
        for project in &projects {
            if let Some(root) = resolve_root(Path::new(&project.workspace_root), true).await
                && real.starts_with(root)
            {
                return true;
            }
        }
        // After every project folder: most tracked folders sit inside one.
        for folder in projects.iter().flat_map(|project| &project.tracked_folders) {
            if let Some(root) = resolve_root(Path::new(folder), true).await
                && real.starts_with(root)
            {
                return true;
            }
        }
        let threads: Vec<ThreadWorktree> = self
            .store
            .read(|conn| conn.all(THREAD_WORKTREES, []))
            .await
            .unwrap_or_default();
        let mut listed = HashMap::new();
        for thread in &threads {
            let path = Path::new(&thread.path);
            if !path.is_absolute() {
                continue;
            }
            let Some(worktree) = resolve_root(path, false).await else {
                continue;
            };
            if !real.starts_with(&worktree) {
                continue;
            }
            // A managed path still has to resolve, so a link elsewhere fails.
            let lexical = resolve_path(path, "");
            if directories.iter().any(|root| lexical.starts_with(root)) {
                return true;
            }
            let project = projects.iter().find(|p| p.id == thread.project_id);
            if let Some(project) = project
                && self
                    .is_project_worktree(&mut listed, project, &worktree)
                    .await
            {
                return true;
            }
        }
        false
    }
}
