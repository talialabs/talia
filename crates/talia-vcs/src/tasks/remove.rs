//! Everything of task folders that deletes.
//!
//! Nothing here deletes a folder with what is in it. A checkout goes through
//! `git worktree remove`; beside the checkouts only links and the folders that
//! leaves empty are removed. git is forced only for a checkout that the same
//! call made moments ago ([`Services::discard_created`],
//! [`Services::discard_checkout`]), where nobody has worked yet.

use std::path::{Path, PathBuf};

use talia_git::{GitDriver, RemoveWorktree};

use super::layout::{Cleared, Commands, LayoutRun};
use super::{Folder, Operation, by_depth, store};
use crate::at_risk::{program_to_wait_for, reason_to_keep};
use crate::error::VcsError;
use crate::feature::Services;
use crate::restore::real_location;
use talia_contracts_rpc::WorktreeLayoutCommandKind as Kind;

/// Unlinks links and removes the folders that leaves empty; files and
/// checkouts stay. True when nothing of `target` is left.
fn remove_links(target: &Path) -> bool {
    let Ok(found) = std::fs::symlink_metadata(target) else {
        return !target.exists();
    };
    if found.is_symlink() {
        return std::fs::remove_file(target).is_ok();
    }
    if !found.is_dir() || target.join(".git").exists() {
        return false;
    }
    let Ok(entries) = std::fs::read_dir(target) else {
        return false;
    };
    let mut empty = true;
    for entry in entries {
        let Ok(entry) = entry else {
            return false;
        };
        let is_file = entry.file_type().map_or(true, |kind| kind.is_file());
        if is_file || !remove_links(&entry.path()) {
            empty = false;
        }
    }
    // Refuses a folder that is not empty.
    empty && std::fs::remove_dir(target).is_ok()
}

/// Whether [`remove_links`] would leave nothing.
fn holds_only_links(target: &Path) -> bool {
    let Ok(found) = std::fs::symlink_metadata(target) else {
        return !target.exists();
    };
    if found.is_symlink() {
        return true;
    }
    if !found.is_dir() || target.join(".git").exists() {
        return false;
    }
    std::fs::read_dir(target).is_ok_and(|mut entries| {
        entries.all(|entry| {
            entry.is_ok_and(|entry| {
                let is_file = entry.file_type().map_or(true, |kind| kind.is_file());
                !is_file && holds_only_links(&entry.path())
            })
        })
    })
}

/// A folder that stays keeps its links.
async fn links_gone(target: &str) -> bool {
    let target = PathBuf::from(target);
    let removed =
        tokio::task::spawn_blocking(move || holds_only_links(&target) && remove_links(&target));
    removed.await.unwrap_or(false)
}

/// Takes away the link at `target` if it leads to `source`, which is what this
/// server made it for. False when something else is there.
pub(super) fn unlink_for_worktree(source: &Path, target: &Path) -> std::io::Result<bool> {
    let leads_to = std::fs::read_link(target)?;
    let base = target.parent().unwrap_or(Path::new("/"));
    if talia_git::resolve_path(base, &leads_to.to_string_lossy()) != source {
        return Ok(false);
    }
    std::fs::remove_file(target)?;
    Ok(true)
}

/// Removes an empty folder, never one with anything in it.
pub(super) fn remove_empty(folder: &Path) {
    let _ = std::fs::remove_dir(folder);
}

async fn git_remove(
    git: &GitDriver,
    repository: &str,
    worktree: &str,
    force: bool,
) -> talia_git::Result<()> {
    let request = RemoveWorktree {
        cwd: repository.into(),
        path: worktree.into(),
        force,
        allow_untracked: false,
    };
    git.remove_worktree(&request).await
}

async fn delete_branch(git: &GitDriver, repository: &str, branch: &str) {
    let deleted = git.delete_local_branch(Path::new(repository), branch, true);
    if let Err(error) = deleted.await {
        tracing::warn!(%error, repository, "could not delete the branch of an abandoned worktree");
    }
}

/// The checkouts of a task folder, children before the folders that hold them.
fn checkouts(folder: &Folder) -> Vec<(String, String)> {
    let mut all: Vec<(String, String)> = folder
        .repositories
        .iter()
        .map(|it| (it.repository_path.clone(), it.worktree_path.clone()))
        .collect();
    if folder.project_is_worktree {
        all.push((folder.project_root.clone(), folder.project_path.clone()));
    }
    all.sort_by_key(|(_, worktree)| by_depth(worktree));
    all
}

fn holds(holder: &str, other: &str) -> bool {
    holder != other && Path::new(other).starts_with(holder)
}

impl Services {
    /// A checkout this call made and that did not work out, say after a
    /// failing hook. `branch` is deleted when this call made it too.
    pub(super) async fn discard_checkout(
        &self,
        repository: &str,
        worktree: &str,
        branch: Option<&str>,
    ) {
        let git = &self.workflow.git;
        if Path::new(worktree).join(".git").is_file()
            && let Err(error) = git_remove(git, repository, worktree, true).await
        {
            tracing::warn!(%error, worktree, "could not remove a failed checkout");
            return;
        }
        if let Some(branch) = branch {
            delete_branch(git, repository, branch).await;
        }
    }

    /// Takes back a creation that failed or was cancelled, before any thread
    /// worked in it. `made_in` are the repositories where this attempt made
    /// `branch`.
    pub(crate) async fn discard_created(&self, folder: &Folder, branch: &str, made_in: &[String]) {
        let git = &self.workflow.git;
        let mut kept = false;
        for (repository, worktree) in checkouts(folder) {
            // What holds links only now, such as a linked project folder, is
            // handled below.
            if !Path::new(&worktree).join(".git").is_file() {
                continue;
            }
            if let Err(error) = git_remove(git, &repository, &worktree, true).await {
                tracing::warn!(%error, worktree, "could not remove a checkout of a failed task folder");
                kept = true;
            }
        }
        for repository in made_in {
            delete_branch(git, repository, branch).await;
        }
        kept = !links_gone(&folder.root).await || kept;
        if !kept && let Err(error) = store::forget(&self.store, &folder.root).await {
            tracing::warn!(%error, "could not forget a task folder");
        }
    }

    /// Why this checkout stays, or `None` when it is gone now. git is not
    /// forced, so it looks once more right before it removes.
    async fn remove_checked(&self, repository: &str, worktree: &str) -> Option<String> {
        let real = real_location(Path::new(worktree)).await;
        let git = &self.workflow.git;
        if let Some(reason) = reason_to_keep(git, &real, true).await {
            return Some(reason);
        }
        let removed = git_remove(git, repository, worktree, false).await;
        removed.err().map(|error| error.to_string())
    }

    /// `vcs.removeWorktree` of a task folder: every checkout that holds
    /// nothing which is nowhere else, then what links to the project. What
    /// stays is reported, and stays recorded.
    pub(crate) async fn remove_task_folder(
        &self,
        cwd: &str,
        folder: Folder,
        commands: Commands,
    ) -> Result<(), VcsError> {
        let refused = |detail: String| {
            VcsError::command("TaskFolders.remove", "git worktree remove", cwd, &detail)
        };
        // Nobody works in it and no project lies in it, looked at for all of
        // it before anything goes.
        self.refuse_task_folder_in_use(cwd, &folder).await?;
        let real = real_location(Path::new(&folder.root)).await;
        if let Some(reason) = program_to_wait_for(self.env.clock.as_ref(), &real).await {
            return Err(VcsError::Kept(reason));
        }

        // The project's own teardown goes first, only when every checkout may
        // go: it cannot be told which to keep.
        let layout = self.layout_command(&folder, Kind::Remove, commands).await;
        if let Some(Cleared::Refused(reason)) = &layout {
            tracing::info!(
                root = folder.root,
                reason,
                "the layout remove command was left out"
            );
        }
        if let Some(Cleared::Run(command)) = layout
            && self.all_saved(&folder).await
        {
            let repositories: Vec<String> = folder
                .repositories
                .iter()
                .map(|it| it.repository_path.clone())
                .collect();
            let never = tokio_util::sync::CancellationToken::new();
            let ran = self.run_layout(LayoutRun {
                operation: Operation::Remove,
                command: &command,
                folder: &folder,
                branch: "",
                base_branch: None,
                repositories: &repositories,
                cancel: &never,
            });
            if let Err(error) = ran.await {
                tracing::warn!(%error, "the layout remove command failed");
            }
            // The command took a while.
            self.refuse_task_folder_in_use(cwd, &folder).await?;
        }

        let git = &self.workflow.git;
        let mut record = folder.clone();
        let mut kept: Vec<(String, String)> = Vec::new();
        let repositories = checkouts(&folder).into_iter().filter(|(_, worktree)| {
            !folder.project_is_worktree || *worktree != folder.project_path
        });
        for (repository, worktree) in repositories {
            if kept.iter().any(|(path, _)| holds(&worktree, path)) {
                kept.push((worktree, "holds a repository that was kept".to_owned()));
                continue;
            }
            if !Path::new(&worktree).exists() {
                if let Err(error) = git.prune_worktrees(Path::new(&repository)).await {
                    tracing::warn!(%error, repository, "could not prune worktrees");
                }
            } else if let Some(reason) = self.remove_checked(&repository, &worktree).await {
                kept.push((worktree, reason));
                continue;
            }
            record
                .repositories
                .retain(|it| it.worktree_path != worktree);
            // After each one, so that a crash leaves a record like the disk.
            let saved = store::put(&self.store, &record, self.env.now().to_string()).await;
            saved.map_err(|error| refused(error.detail))?;
        }

        let project = folder.project_path.as_str();
        let holds_kept = kept.iter().any(|(path, _)| holds(project, path));
        if holds_kept {
            if Path::new(project).exists() {
                kept.push((
                    project.to_owned(),
                    "holds a repository that was kept".to_owned(),
                ));
            }
        } else if folder.project_is_worktree {
            if Path::new(project).exists()
                && let Some(reason) = self.remove_checked(&folder.project_root, project).await
            {
                kept.push((project.to_owned(), reason));
            }
        } else if !links_gone(project).await {
            kept.push((
                project.to_owned(),
                "has files that exist only in this folder".to_owned(),
            ));
        }
        if kept.is_empty() && !links_gone(&folder.root).await {
            kept.push((
                folder.root.clone(),
                "has files that exist only in this folder".to_owned(),
            ));
        }
        if kept.is_empty() {
            let forgotten = store::forget(&self.store, &folder.root).await;
            return forgotten.map_err(|error| refused(error.detail));
        }
        let kept: Vec<String> = kept
            .iter()
            .map(|(path, reason)| format!("{path} ({reason})"))
            .collect();
        Err(VcsError::Kept(format!("Kept {}.", kept.join(", "))))
    }

    /// Whether no checkout has work that is nowhere else. One that holds
    /// others is asked about its tracked files only.
    async fn all_saved(&self, folder: &Folder) -> bool {
        let git = &self.workflow.git;
        let all = checkouts(folder);
        for (_, worktree) in &all {
            let path = Path::new(worktree);
            if !path.exists() {
                continue;
            }
            let holder = all.iter().any(|(_, other)| holds(worktree, other));
            let saved = if holder {
                matches!(git.has_tracked_changes(path).await, Ok(false))
            } else {
                matches!(git.unsaved_work(path).await, Ok(None))
            };
            if !saved {
                return false;
            }
        }
        true
    }
}
