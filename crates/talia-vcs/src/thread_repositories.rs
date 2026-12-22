//! The repositories a thread reaches besides its own folder: the tracked ones
//! and the submodules (`WorkspaceFolders.forThread` and `submodules`). Their
//! checkpoints are taken together with the thread's.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use async_trait::async_trait;
use talia_kernel::{Cause, ThreadRepositories, ThreadRepository, ThreadTaskFolder, cause};
use talia_model::ProjectId;

use crate::feature::{Services, Shared};
use crate::tasks::store;
use crate::{records, scan};

/// `THREAD_SUBMODULES_MAX`: each one costs a `git status` per turn.
const MOST_SUBMODULES: usize = 32;

/// A checkout, and where the project has the same one.
struct Root {
    path: PathBuf,
    identity: PathBuf,
}

/// Bounds the walk: a `.gitmodules` can name a path twice, or link back.
struct Budget {
    left: usize,
    visited: HashSet<PathBuf>,
}

/// `submodulesBelow`
fn below(root: &Root, budget: &mut Budget, found: &mut Vec<ThreadRepository>) {
    let mut asked = HashSet::new();
    for relative in scan::declared_submodules(&root.path) {
        if !asked.insert(relative.clone()) {
            continue;
        }
        let path = talia_git::resolve_path(&root.path, &relative);
        let identity = talia_git::resolve_path(&root.identity, &relative);
        if path == root.path || !path.starts_with(&root.path) || budget.left == 0 {
            continue;
        }
        // One that was never initialized is an empty folder.
        if !path.join(".git").exists() {
            continue;
        }
        let real = scan::real(&path);
        // A committed link on the way must not lead out of the repository.
        if !real.starts_with(scan::real(&root.path)) || !budget.visited.insert(real) {
            continue;
        }
        budget.left -= 1;
        let name = path.file_name().unwrap_or_default();
        found.push(ThreadRepository {
            name: name.to_string_lossy().into_owned(),
            path: path.to_string_lossy().into_owned(),
            repository_path: identity.to_string_lossy().into_owned(),
        });
        below(&Root { path, identity }, budget, found);
    }
}

/// `submodulesOf`
fn submodules(roots: &[Root]) -> Vec<ThreadRepository> {
    let mut budget = Budget {
        left: MOST_SUBMODULES,
        visited: roots.iter().map(|root| scan::real(&root.path)).collect(),
    };
    let mut found = Vec::new();
    for root in roots {
        below(root, &mut budget, &mut found);
    }
    found.retain(|it| roots.iter().all(|root| root.path != Path::new(&it.path)));
    found
}

impl Services {
    async fn repositories_of_thread(
        &self,
        project_id: &str,
        worktree: Option<&str>,
    ) -> Result<Vec<ThreadRepository>, Cause> {
        let folders = self.folders_of_thread(project_id, worktree).await?.folders;
        let task = match worktree {
            Some(worktree) if !folders.is_empty() => {
                let found = store::find_containing(&self.store, worktree).await;
                found.map_err(cause)?
            }
            _ => None,
        };
        // The checkouts of a task folder stand in for those of the project.
        let source = |path: &str| {
            let task = task.as_ref()?;
            let recorded = task.repositories.iter();
            let recorded = recorded.into_iter().find(|it| it.worktree_path == path);
            recorded.map(|it| it.repository_path.clone()).or_else(|| {
                let below = Path::new(path).strip_prefix(&task.root).ok()?;
                let source = Path::new(&task.anchor).join(below);
                Some(source.to_string_lossy().into_owned())
            })
        };
        let mut found: Vec<_> = folders
            .into_iter()
            .filter(|folder| folder.is_git_repository)
            .map(|folder| ThreadRepository {
                repository_path: source(&folder.path).unwrap_or_else(|| folder.path.clone()),
                name: folder.name,
                path: folder.path,
            })
            .collect();
        // A worktree can outlive its project; its submodules are then named by
        // where they are.
        let project = records::project(&self.store, project_id).await;
        let project = project.ok().flatten().map(|it| it.workspace_root);
        let Some(own) = worktree.or(project.as_deref()) else {
            return Ok(found);
        };
        let resolved = |path: &str| talia_git::resolve_path(Path::new(path), "");
        let mut roots = vec![Root {
            path: resolved(own),
            identity: resolved(project.as_deref().unwrap_or(own)),
        }];
        // A checkout of a task folder has a name of its own in the project.
        // Upstream looks below it twice at once and takes whichever ends first.
        roots.retain(|root| found.iter().all(|it| root.path != Path::new(&it.path)));
        roots.extend(found.iter().map(|it| Root {
            path: PathBuf::from(&it.path),
            identity: PathBuf::from(&it.repository_path),
        }));
        let below = tokio::task::spawn_blocking(move || submodules(&roots));
        found.extend(below.await.map_err(cause)?);
        Ok(found)
    }
}

#[async_trait]
impl ThreadRepositories for Shared {
    async fn of_thread(
        &self,
        project_id: &ProjectId,
        worktree_path: Option<&str>,
    ) -> Result<Vec<ThreadRepository>, Cause> {
        self.get()
            .repositories_of_thread(project_id.as_str(), worktree_path)
            .await
    }

    async fn task_folder(&self, worktree_path: &str) -> Result<Option<ThreadTaskFolder>, Cause> {
        let found = store::find_containing(&self.get().store, worktree_path).await;
        Ok(found.map_err(cause)?.map(|it| ThreadTaskFolder {
            project_is_worktree: it.project_is_worktree,
            worktrees: { it.repositories.into_iter() }
                .map(|it| it.worktree_path)
                .collect(),
        }))
    }
}
