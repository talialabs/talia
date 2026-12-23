//! Gives a repository its worktree in a thread's task folder
//! (`TaskFolders.addRepository`).

use std::path::Path;
use std::sync::atomic::Ordering;

use talia_git::NewWorktree;
use talia_model::ThreadId;

use super::remove::{remove_empty, unlink_for_worktree};
use super::repositories::{is_repository, is_submodule, occupied, project_folders};
use super::{Folder, Operation, Repository, TaskError, absolute, create, detail_of, failed, store};
use crate::feature::Services;
use crate::records;
use crate::worktree_base;

fn refuse(detail: impl Into<String>) -> TaskError {
    TaskError::new(Operation::AddRepository, detail)
}

/// Makes room for a worktree at `relative` inside a linked folder: a link on
/// the way becomes a real folder linking its other entries. Anything there
/// that this server did not link stays.
fn open_linked_path(source: &Path, target: &Path, relative: &Path) -> std::io::Result<bool> {
    let destination = source.join(relative);
    let mut source = source.to_owned();
    let mut target = target.to_owned();
    let segments: Vec<_> = relative.components().collect();
    for (index, segment) in segments.iter().enumerate() {
        source.push(segment);
        target.push(segment);
        let last = index + 1 == segments.len();
        if target.is_symlink() {
            if !unlink_for_worktree(&source, &target)? {
                return Ok(false);
            }
            if !last {
                create::link_folder(&source, &target, std::slice::from_ref(&destination))?;
            }
        } else if !last {
            std::fs::create_dir_all(&target)?;
        }
    }
    Ok(true)
}

impl Services {
    async fn worktree_of_thread(
        &self,
        thread_id: &ThreadId,
    ) -> Result<(String, String, String), TaskError> {
        let unread = failed(Operation::AddRepository, "Could not read the thread");
        let thread = records::thread_place(&self.store, thread_id.as_str()).await;
        thread
            .map_err(unread)?
            .and_then(|thread| Some((thread.worktree?, thread.branch?, thread.project_id)))
            .ok_or_else(|| refuse("This thread does not work in a worktree."))
    }

    async fn task_folder_of(&self, path: &str) -> Result<Folder, TaskError> {
        let found = store::find_containing(&self.store, path).await?;
        found.ok_or_else(|| refuse(format!("\"{path}\" is not inside a task folder.")))
    }

    pub(crate) async fn add_task_repository(
        &self,
        thread_id: &ThreadId,
        repository_path: &str,
    ) -> Result<Folder, TaskError> {
        let (worktree, _, project_id) = self.worktree_of_thread(thread_id).await?;
        let start_from_origin = self.starts_from_origin(&project_id);
        let found = self.task_folder_of(&worktree).await?;
        // The same lock that restore and cleanup take for the thread's folder.
        let _one = self.leases.folder(Path::new(&found.project_path)).await;
        // Read again: the thread may have been deleted or moved meanwhile, and
        // another add may have landed.
        let (worktree, branch, _) = self.worktree_of_thread(thread_id).await?;
        let folder = self.task_folder_of(&found.root).await?;
        if self.task_folder_of(&worktree).await?.root != folder.root {
            return Err(refuse("This thread does not work in a worktree."));
        }
        // The thread's record lags a rename of its branch, so a checkout says
        // which one it is.
        let checkout = folder.project_is_worktree.then_some(&folder.project_path);
        let checkout = checkout.or_else(|| folder.repositories.first().map(|it| &it.worktree_path));
        let branch = match checkout {
            Some(checkout) => {
                let current = self.workflow.git.current_branch(Path::new(checkout)).await;
                current.ok().flatten().unwrap_or(branch)
            }
            None => branch,
        };

        let unread = failed(Operation::AddRepository, "Could not read the project");
        let project = records::project(&self.store, &folder.project_id).await;
        let project = project
            .map_err(&unread)?
            .ok_or_else(|| refuse(format!("Project {} was not found.", folder.project_id)))?;
        let stored = records::tracked_folders(&self.store, &folder.project_id).await;
        let stored = stored.map_err(&unread)?.unwrap_or_default();
        let path = absolute(repository_path);
        let tracked = project_folders(&project.workspace_root, stored).await;
        let tracked = tracked
            .iter()
            .find(|it| absolute(it.path.as_str()) == path)
            .ok_or_else(|| {
                refuse(format!(
                    "\"{repository_path}\" is not a tracked folder of the project."
                ))
            })?;
        let name = tracked.name.to_string();
        let repository = path.to_string_lossy().into_owned();
        if !is_repository(&path) {
            return Err(refuse(format!(
                "\"{repository_path}\" is not a Git repository."
            )));
        }
        if is_submodule(&path) {
            return Err(refuse(format!(
                "{name} is a submodule, so it comes with its repository."
            )));
        }
        if folder
            .repositories
            .iter()
            .any(|it| it.repository_path == repository)
        {
            return Err(refuse(format!(
                "{name} already has a worktree in this thread."
            )));
        }
        if !path.starts_with(&folder.anchor) {
            return Err(refuse(format!(
                "{name} lies outside the folders this thread's worktree was laid out for. Start a new worktree thread to include it."
            )));
        }
        let worktree = folder.mapped(&repository);
        let target = Path::new(&worktree);
        let inside_linked = !folder.project_is_worktree
            && path.starts_with(&folder.project_root)
            && repository != folder.project_root;
        // The link can be the path itself or a folder above it.
        let was_linked = inside_linked
            && matches!(
                (std::fs::canonicalize(target), std::fs::canonicalize(&path)),
                (Ok(linked), Ok(original)) if linked == original
            );
        let opened = match path.strip_prefix(&folder.project_root) {
            Ok(relative) if inside_linked => open_linked_path(
                Path::new(&folder.project_root),
                Path::new(&folder.project_path),
                relative,
            )
            .map_err(failed(
                Operation::AddRepository,
                "Could not prepare the folder",
            ))?,
            _ => true,
        };
        if !opened || occupied(target) {
            return Err(refuse(format!(
                "{worktree} already holds files, so no worktree can go there."
            )));
        }
        // The link that the worktree took the place of comes back when the
        // worktree does not stay.
        let relink = || {
            if was_linked {
                remove_empty(target);
                if let Err(error) = std::os::unix::fs::symlink(&path, target) {
                    tracing::warn!(%error, worktree, "could not put a link back");
                }
            }
        };
        let existing = self
            .workflow
            .git
            .list_local_branch_names(&path)
            .await
            .map_err(failed(Operation::AddRepository, "Could not list branches"))?
            .contains(&branch);
        let (made, started_at) = self
            .check_out_added(
                &folder,
                &repository,
                &worktree,
                &branch,
                existing,
                start_from_origin,
            )
            .await;
        if let Err(error) = made {
            let ours = self
                .branch_to_take_back(&repository, &branch, started_at.as_deref())
                .await;
            self.discard_checkout(&folder, &repository, &worktree, ours)
                .await;
            relink();
            return Err(refuse(format!(
                "Could not create the {name} worktree: {}",
                detail_of(&error)
            )));
        }
        let mut updated = folder.clone();
        updated.repositories.push(Repository {
            repository_path: repository.clone(),
            worktree_path: worktree.clone(),
            name,
        });
        if let Err(error) = store::put(&self.store, &updated, self.env.now().to_string()).await {
            let ours = self
                .branch_to_take_back(&repository, &branch, started_at.as_deref())
                .await;
            self.discard_checkout(&folder, &repository, &worktree, ours)
                .await;
            relink();
            return Err(error);
        }
        Ok(updated)
    }

    /// `branch`, when the attempt that failed started it at `started_at` and it
    /// is still there. One it cannot be sure of stays.
    async fn branch_to_take_back<'a>(
        &self,
        repository: &str,
        branch: &'a str,
        started_at: Option<&str>,
    ) -> Option<&'a str> {
        let at = started_at?;
        let untouched = create::still_at(&self.workflow.git, repository, branch, at);
        untouched.await.then_some(branch)
    }

    /// The thread's branch, checked out when it is there and else started as
    /// for a new task folder. With it the commit at which git said it started
    /// the branch, when it did so here.
    async fn check_out_added(
        &self,
        folder: &Folder,
        repository: &str,
        worktree: &str,
        branch: &str,
        existing: bool,
        start_from_origin: bool,
    ) -> (talia_git::Result<()>, Option<String>) {
        let git = &self.workflow.git;
        if let Some(parent) = Path::new(worktree).parent() {
            // A failure shows when git makes the worktree.
            let _ = std::fs::create_dir_all(parent);
        }
        let request = if existing {
            NewWorktree {
                cwd: repository.into(),
                ref_name: branch.to_owned(),
                new_ref_name: None,
                base_ref_name: None,
                path: Some(worktree.to_owned()),
            }
        } else {
            let base = folder.base_branch.as_deref();
            let start = self
                .repository_start(git, repository, start_from_origin, base)
                .await;
            let start = match start {
                Ok(start) => start,
                Err(error) => return (Err(error), None),
            };
            NewWorktree {
                cwd: repository.into(),
                ref_name: start.0,
                new_ref_name: Some(branch.to_owned()),
                base_ref_name: Some(start.1),
                path: Some(worktree.to_owned()),
            }
        };
        let settings = self.worktree_settings(repository).await;
        let at = self.commit_at(repository, &request.ref_name).await;
        let (progress, branched) = create::noting_branch(None);
        let made = worktree_base::create_worktree(git, &request, &settings, Some(&progress)).await;
        let started_at = at.filter(|_| branched.load(Ordering::Relaxed));
        (made.map(drop), started_at)
    }

    /// The project's `newWorktreesStartFromOrigin`.
    pub(crate) fn starts_from_origin(&self, project_id: &str) -> bool {
        let settings = self.settings.current();
        let mut overrides = settings.project_settings_overrides.iter();
        let own = overrides.find(|(id, _)| id.as_str() == project_id);
        let own = own.and_then(|(_, own)| own.new_worktrees_start_from_origin);
        own.unwrap_or(settings.new_worktrees_start_from_origin)
    }
}
