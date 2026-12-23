//! The folders a thread works in besides its own
//! (`WorkspaceFolders.forThread`), which its agent is told about and granted.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use async_trait::async_trait;
use talia_kernel::{Cause, ThreadFolders, cause};
use talia_model::ProjectId;
use talia_provider::{Workspace, WorkspaceFolder};

use super::repositories::{is_repository, project_folders};
use super::{Folder, store};
use crate::feature::{Services, Shared};
use crate::records;
use crate::restore::real_location;

/// As many as Linux follows.
const MOST_LINKS: usize = 40;

fn nothing() -> Workspace {
    Workspace {
        folders: Vec::new(),
        extra_roots: Vec::new(),
    }
}

impl Services {
    /// The tracked repositories someone checked out where the task folder
    /// would have put them, after it was made (`checkedOutSince`). Only those
    /// inside the thread's own folder count: they need no grant.
    async fn checked_out_since(
        &self,
        cwd: &str,
        folder: &Folder,
    ) -> Result<Vec<WorkspaceFolder>, Cause> {
        let project = records::project(&self.store, &folder.project_id).await;
        let Some(project) = project.map_err(cause)? else {
            return Ok(Vec::new());
        };
        let stored = records::tracked_folders(&self.store, &folder.project_id).await;
        let stored = stored.map_err(cause)?.unwrap_or_default();
        let recorded = |path: &str| {
            let mut all = folder.repositories.iter();
            all.any(|it| it.repository_path == path || it.worktree_path == path)
        };
        let cwd = real_location(Path::new(cwd)).await;
        let mut found = Vec::new();
        for tracked in project_folders(&project.workspace_root, stored).await {
            let source = tracked.path.as_str();
            if recorded(source) || !Path::new(source).starts_with(&folder.anchor) {
                continue;
            }
            let checkout = folder.mapped(source);
            if recorded(&checkout) || !Path::new(&checkout).join(".git").exists() {
                continue;
            }
            let real = real_location(Path::new(&checkout)).await;
            if real != cwd && real.starts_with(&cwd) {
                found.push(WorkspaceFolder {
                    name: tracked.name.to_string(),
                    path: checkout,
                    is_git_repository: true,
                });
            }
        }
        Ok(found)
    }

    pub(crate) async fn folders_of_thread(
        &self,
        project_id: &str,
        worktree: Option<&str>,
    ) -> Result<Workspace, Cause> {
        let mut task_root = None;
        let (folders, own) = match worktree {
            // A task folder's worktrees stand in for the tracked folders: the
            // thread is told about only those, never the checkouts they were
            // made from. A plain worktree has none.
            Some(worktree) => {
                let found = store::find_containing(&self.store, worktree).await;
                let Some(found) = found.map_err(cause)? else {
                    return Ok(nothing());
                };
                let since = self.checked_out_since(worktree, &found).await?;
                task_root = Some(real_location(Path::new(&found.root)).await);
                let checkouts = found.repositories.into_iter();
                let mut folders: Vec<_> = checkouts
                    .map(|it| WorkspaceFolder {
                        name: it.name,
                        path: it.worktree_path,
                        is_git_repository: true,
                    })
                    .collect();
                folders.extend(since);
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
        let extra_roots = extra_roots(&own, task_root.as_deref(), &folders).await;
        Ok(Workspace {
            folders,
            extra_roots,
        })
    }
}

/// The links that resolving `path` goes through, each where it lies. `None` when
/// they never end.
async fn links_on_the_way(path: &Path) -> Option<Vec<PathBuf>> {
    fn parts(path: &Path) -> impl Iterator<Item = OsString> {
        let parts = path.components().rev();
        parts.map(|part| part.as_os_str().to_owned())
    }
    let mut ahead: Vec<OsString> = parts(path).collect();
    let mut at = PathBuf::new();
    let mut links = Vec::new();
    while let Some(part) = ahead.pop() {
        if part == ".." {
            at.pop();
            continue;
        }
        // The root takes the place of what came before it.
        let next = at.join(part);
        let Ok(target) = tokio::fs::read_link(&next).await else {
            at = next;
            continue;
        };
        if links.len() == MOST_LINKS {
            return None;
        }
        links.push(next);
        ahead.extend(parts(&target));
    }
    Some(links)
}

/// A folder outside the thread's own.
struct Outside<'a> {
    stored: &'a str,
    real: PathBuf,
    links: Vec<PathBuf>,
}

impl Outside<'_> {
    /// Whether whoever may write in `places` chooses where this folder leads.
    fn steered_from(&self, places: &[PathBuf]) -> bool {
        let mut links = self.links.iter();
        links.any(|link| places.iter().any(|place| link.starts_with(place)))
    }
}

/// What the agent may write to besides its own folder, without asking.
///
/// An agent can replace a folder where it may write with a link, to the home
/// folder, say. So a folder that is reached through a link lying in its own
/// folder, its task folder or another of these folders gives nothing; it stays
/// in the list, and the agent has to ask. Upstream grants the link's target.
async fn extra_roots(
    own: &Path,
    task_root: Option<&Path>,
    folders: &[WorkspaceFolder],
) -> Vec<String> {
    let mut outside = Vec::new();
    for folder in folders {
        let path = Path::new(&folder.path);
        let real = real_location(path).await;
        if real.starts_with(own) {
            continue;
        }
        if let Some(links) = links_on_the_way(path).await {
            let stored = folder.path.as_str();
            outside.push(Outside {
                stored,
                real,
                links,
            });
        }
    }
    let written = |folders: &[Outside<'_>], linked: bool| -> Vec<PathBuf> {
        let folders = folders.iter().filter(|it| linked || it.links.is_empty());
        let reals = folders.map(|it| it.real.as_path());
        let all = [own].into_iter().chain(task_root).chain(reals);
        all.map(Path::to_owned).collect()
    };
    // First by the places no link leads to: a folder that now leads to a large
    // place must not make that place count against the others.
    let places = written(&outside, false);
    outside.retain(|it| !it.steered_from(&places));
    let places = written(&outside, true);
    outside.retain(|it| !it.steered_from(&places));

    let mut roots: Vec<String> = Vec::new();
    for folder in &outside {
        // One inside another is writable with it. Its own name is one the agent
        // could give a link during the session, and sandboxes follow it then.
        let mut others = outside.iter();
        if others.any(|it| folder.real != it.real && folder.real.starts_with(&it.real)) {
            continue;
        }
        // Both spellings: agents are told the stored path, sandboxes check the
        // real one.
        for path in [
            folder.stored.to_owned(),
            folder.real.to_string_lossy().into_owned(),
        ] {
            if !roots.contains(&path) {
                roots.push(path);
            }
        }
    }
    roots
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
