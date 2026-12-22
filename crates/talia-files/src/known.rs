//! Which folders a client may write in (`workspace/KnownWorkspaces.ts`):
//! projects and their tracked folders, the managed worktree folders, and the
//! worktrees threads work in.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use serde::Deserialize;
use serde_json::Value;
use talia_app::{Need, Want};
use talia_kernel::SettingsReader;
use talia_store::rusqlite::{self, Row};
use talia_store::{FromRow, Json, Query, Store};

use crate::errno::{NodeError, defect, lossy, walk_realpath};
use crate::git::Git;
use crate::host::{expand_home, is_within};
use crate::node_path;
use crate::search::blocking;

#[derive(Deserialize)]
struct TrackedFolder {
    path: String,
}

struct Project {
    id: String,
    root: String,
    tracked: Vec<String>,
}

impl FromRow for Project {
    fn from_row(row: &Row<'_>) -> rusqlite::Result<Self> {
        let tracked: Option<Json<Vec<TrackedFolder>>> = row.get(2)?;
        Ok(Self {
            id: row.get(0)?,
            root: row.get(1)?,
            tracked: tracked
                .map(|Json(folders)| folders.into_iter().map(|folder| folder.path).collect())
                .unwrap_or_default(),
        })
    }
}

/// A thread's worktree and its project.
struct Bound {
    worktree: String,
    project: String,
}

impl FromRow for Bound {
    fn from_row(row: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            worktree: row.get(0)?,
            project: row.get(1)?,
        })
    }
}

#[derive(Clone)]
pub(crate) struct Known {
    pub store: Need<Store>,
    pub settings: Want<dyn SettingsReader>,
    pub git: Git,
    pub home: String,
    pub process_cwd: String,
    /// Where worktrees go unless a setting says otherwise.
    pub worktrees: String,
}

/// A root that grants access: links resolved, never the file system's own
/// root. With `allow_missing` a folder that is not there counts as written.
fn resolve_root(process_cwd: &str, value: &str, allow_missing: bool) -> Option<String> {
    let resolved = node_path::resolve(process_cwd, value);
    let root = match walk_realpath(&resolved) {
        Ok(real) => real,
        Err(error) if allow_missing && error.is_missing() => resolved,
        Err(_) => return None,
    };
    (node_path::dirname(&root) != root).then_some(root)
}

impl Known {
    /// The managed worktree folders, as named.
    fn managed(&self) -> Vec<String> {
        let settings = self.settings.get().map(|reader| reader.current());
        let mut folders = vec![self.worktrees.clone()];
        let Some(settings) = settings else {
            return folders;
        };
        let earlier = settings.previous_worktrees_directories.iter();
        let named = std::iter::once(settings.worktrees_directory.as_str())
            .chain(earlier.map(|folder| folder.as_str()));
        for setting in named {
            if setting.is_empty() {
                continue;
            }
            let expanded = expand_home(setting, &self.home);
            if !expanded.starts_with('/') {
                continue;
            }
            let folder = node_path::resolve(&self.process_cwd, &expanded);
            if node_path::dirname(&folder) != folder && !folders.contains(&folder) {
                folders.push(folder);
            }
        }
        folders
    }

    async fn projects(&self) -> Vec<Project> {
        self.store
            .get()
            .read(|conn| {
                conn.all(
                    "SELECT project_id, workspace_root, tracked_folders_json
                     FROM projection_projects WHERE deleted_at IS NULL",
                    [],
                )
            })
            .await
            .unwrap_or_default()
    }

    async fn thread_worktrees(&self) -> Vec<Bound> {
        self.store
            .get()
            .read(|conn| {
                conn.all(
                    "SELECT DISTINCT
                       CASE WHEN json_valid(payload_json)
                         THEN json_extract(payload_json, '$.worktreePath') END,
                       project_id
                     FROM orchestration_v2_projection_threads
                     WHERE deleted_at IS NULL
                       AND CASE WHEN json_valid(payload_json)
                         THEN json_extract(payload_json, '$.worktreePath') END IS NOT NULL",
                    [],
                )
            })
            .await
            .unwrap_or_default()
    }

    /// What git lists as the worktrees of `repository`, links resolved.
    async fn listed(&self, repository: &str) -> Vec<String> {
        let paths = self
            .git
            .driver()
            .list_worktree_paths(Path::new(repository))
            .await
            .unwrap_or_default();
        let process_cwd = self.process_cwd.clone();
        blocking(move || {
            paths
                .iter()
                .filter_map(|path| resolve_root(&process_cwd, &lossy(path), false))
                .collect()
        })
        .await
    }

    /// Whether `real`, a path with its links resolved, is in a known folder.
    pub(crate) async fn contains(&self, real: &str) -> bool {
        let managed = self.managed();
        let projects = self.projects().await;
        // Most tracked folders sit inside a project's and need no lookup.
        let roots: Vec<String> = managed
            .iter()
            .chain(projects.iter().map(|project| &project.root))
            .chain(projects.iter().flat_map(|project| &project.tracked))
            .cloned()
            .collect();
        let (process_cwd, asked) = (self.process_cwd.clone(), real.to_owned());
        let found = blocking(move || {
            roots.iter().any(|root| {
                resolve_root(&process_cwd, root, true).is_some_and(|root| is_within(&asked, &root))
            })
        })
        .await;
        if found {
            return true;
        }
        let mut listed: HashMap<String, Vec<String>> = HashMap::new();
        for bound in self.thread_worktrees().await {
            if !bound.worktree.starts_with('/') {
                continue;
            }
            let (process_cwd, path) = (self.process_cwd.clone(), bound.worktree.clone());
            let Some(worktree) = blocking(move || resolve_root(&process_cwd, &path, false)).await
            else {
                continue;
            };
            if !is_within(real, &worktree) {
                continue;
            }
            let named = node_path::resolve(&self.process_cwd, &bound.worktree);
            if managed.iter().any(|folder| is_within(&named, folder)) {
                return true;
            }
            let Some(project) = projects.iter().find(|p| p.id == bound.project) else {
                continue;
            };
            if !listed.contains_key(&project.id) {
                let paths = self.listed(&project.root).await;
                listed.insert(project.id.clone(), paths);
            }
            if listed[&project.id].contains(&worktree) {
                return true;
            }
        }
        false
    }

    /// `assertContains`: the `UnknownWorkspaceError` for a `cwd` that is not
    /// there or in no known folder.
    pub(crate) async fn refusal(self: Arc<Self>, cwd: &str) -> Option<Value> {
        // `..` collapses on the path as named before links resolve, as the
        // write does.
        let resolved = node_path::resolve(&self.process_cwd, cwd);
        let asked = resolved.clone();
        // Node's own walk, whose errors reach the client.
        let real = blocking(move || walk_realpath(&asked)).await;
        let message = format!(
            "'{cwd}' is not a registered project, a tracked folder, a managed worktree, or a thread's worktree."
        );
        let cause = match real {
            Ok(real) if self.contains(&real).await => return None,
            Ok(_) => None,
            Err(error) => Some(platform_error(&error, "realPath", &resolved)),
        };
        Some(defect("UnknownWorkspaceError", &message, cause))
    }
}

/// Effect's `PlatformError` of a `FileSystem` call.
pub(crate) fn platform_error(error: &NodeError, method: &str, path: &str) -> Value {
    defect(
        "PlatformError",
        &format!("{}: FileSystem.{method} ({path})", error.platform_reason()),
        Some(error.defect()),
    )
}
