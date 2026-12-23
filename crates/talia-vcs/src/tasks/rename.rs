//! One new branch name in every checkout of a task folder
//! (`TaskFolders.renameBranch`).

use std::collections::BTreeSet;
use std::path::Path;

use super::create::common_dir;
use super::names::free_branch_name;
use super::{Folder, Operation, TaskError, store};
use crate::feature::Services;

impl Services {
    /// The task folder whose project folder is `worktree`.
    pub(crate) async fn task_folder_at(&self, worktree: &str) -> Option<Folder> {
        let found = store::find_containing(&self.store, worktree).await;
        let found = found.unwrap_or_else(|error| {
            tracing::warn!(%error, "could not read the task folders");
            None
        });
        found.filter(|folder| folder.project_path == worktree || folder.root == worktree)
    }

    /// Renames `old` to one name that is free in every checkout, everywhere or
    /// nowhere. Returns the name.
    pub(crate) async fn rename_task_branch(
        &self,
        folder: &Folder,
        old: &str,
        wanted: &str,
    ) -> Result<String, TaskError> {
        let failed = |error: talia_git::Error| {
            TaskError::new(
                Operation::Create,
                format!("Could not rename the branch: {error}"),
            )
        };
        let _one = self.leases.folder(Path::new(&folder.project_path)).await;
        // Read again: an add or a removal may have landed while this waited.
        let found = store::find_containing(&self.store, &folder.root).await?;
        let folder = found.ok_or_else(|| {
            TaskError::new(
                Operation::Create,
                format!("\"{}\" is not inside a task folder.", folder.root),
            )
        })?;
        let git = &self.workflow.git;
        let project = folder.project_is_worktree.then_some(&folder.project_path);
        let checkouts: Vec<&String> = project
            .into_iter()
            .chain(folder.repositories.iter().map(|it| &it.worktree_path))
            .collect();
        if checkouts.is_empty() || old == wanted {
            return Ok(old.to_owned());
        }
        // Launches can pick the same name. Those that share a repository take
        // turns in it, so that the second gets a number (`branchRenameLocks`).
        // Taken in one order, so that two never wait for each other.
        let project = folder.project_is_worktree.then_some(&folder.project_root);
        let shared = folder.repositories.iter().map(|it| &it.repository_path);
        let mut repositories = BTreeSet::new();
        for repository in project.into_iter().chain(shared) {
            let common = common_dir(git, repository).await;
            repositories.insert(common.map_or_else(
                || repository.clone(),
                |it| it.to_string_lossy().into_owned(),
            ));
        }
        let mut turns = Vec::new();
        for repository in &repositories {
            turns.push(self.branch_renames.lock(repository).await);
        }
        let mut names = Vec::new();
        for checkout in &checkouts {
            let listed = git.list_local_branch_names(Path::new(checkout)).await;
            let mut listed = listed.map_err(failed)?;
            listed.retain(|name| name != old);
            names.push(listed);
        }
        let branch = free_branch_name(wanted, &names);
        let mut renamed = Vec::new();
        for checkout in checkouts {
            let done = git.rename_branch(Path::new(checkout), old, &branch, true);
            if let Err(error) = done.await {
                for checkout in renamed {
                    let back = git.rename_branch(Path::new(checkout), &branch, old, true);
                    if let Err(error) = back.await {
                        tracing::warn!(%error, "could not give a branch its old name back");
                    }
                }
                return Err(failed(error));
            }
            renamed.push(checkout);
        }
        Ok(branch)
    }
}
