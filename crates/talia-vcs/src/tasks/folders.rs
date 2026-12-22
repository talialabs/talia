//! The folders a thread works in besides its own
//! (`WorkspaceFolders.forThread`), which its agent is told about and granted.

use std::path::Path;

use async_trait::async_trait;
use talia_kernel::{Cause, ThreadFolders, cause};
use talia_model::ProjectId;
use talia_provider::{Workspace, WorkspaceFolder};

use super::repositories::{is_repository, project_folders};
use super::store;
use crate::feature::{Services, Shared};
use crate::records;
use crate::restore::real_location;

fn nothing() -> Workspace {
    Workspace {
        folders: Vec::new(),
        extra_roots: Vec::new(),
    }
}

impl Services {
    pub(crate) async fn folders_of_thread(
        &self,
        project_id: &str,
        worktree: Option<&str>,
    ) -> Result<Workspace, Cause> {
        let (folders, own) = match worktree {
            // A task folder's worktrees stand in for the tracked folders: the
            // thread is told about only those, never the checkouts they were
            // made from. A plain worktree has none.
            Some(worktree) => {
                let found = store::find_containing(&self.store, worktree).await;
                let Some(found) = found.map_err(cause)? else {
                    return Ok(nothing());
                };
                let checkouts = found.repositories.into_iter();
                let folders: Vec<_> = checkouts
                    .map(|it| WorkspaceFolder {
                        name: it.name,
                        path: it.worktree_path,
                        is_git_repository: true,
                    })
                    .collect();
                (folders, worktree.to_owned())
            }
            None => {
                let project = records::project(&self.store, project_id).await;
                let Some(project) = project.map_err(cause)? else {
                    return Ok(nothing());
                };
                let stored = records::tracked_folders(&self.store, project_id).await;
                let stored = stored.map_err(cause)?.unwrap_or_default();
                let tracked = project_folders(&project.workspace_root, stored).await;
                let folders: Vec<_> = tracked
                    .into_iter()
                    .filter(|it| Path::new(it.path.as_str()).is_dir())
                    .map(|it| WorkspaceFolder {
                        name: it.name.to_string(),
                        is_git_repository: is_repository(Path::new(it.path.as_str())),
                        path: it.path.to_string(),
                    })
                    .collect();
                (folders, project.workspace_root)
            }
        };
        let own = real_location(Path::new(&own)).await;
        let mut extra_roots: Vec<String> = Vec::new();
        for folder in &folders {
            let real = real_location(Path::new(&folder.path)).await;
            if real.starts_with(&own) {
                continue;
            }
            // Both spellings: agents are told the stored path, sandboxes check
            // the real one.
            for path in [folder.path.clone(), real.to_string_lossy().into_owned()] {
                if !extra_roots.contains(&path) {
                    extra_roots.push(path);
                }
            }
        }
        Ok(Workspace {
            folders,
            extra_roots,
        })
    }
}

#[async_trait]
impl ThreadFolders for Shared {
    async fn for_thread(
        &self,
        project_id: &ProjectId,
        worktree_path: Option<&str>,
    ) -> Result<Workspace, Cause> {
        let services = self.get();
        services
            .folders_of_thread(project_id.as_str(), worktree_path)
            .await
    }
}
