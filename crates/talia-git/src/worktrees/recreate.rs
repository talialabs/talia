//! Where the branch of a worktree that is gone is found again
//! (`addCheckout` and `resolveRecreateBase` of `restoreMissingWorktree.ts`,
//! `resolvePublishedBranchRef` of `GitVcsDriverCore.ts`).

use std::path::Path;

use super::{NewWorktree, WorktreeSettings};
use crate::actions::publish_name;
use crate::core::Exec;
use crate::driver::GitDriver;
use crate::error::Result;

impl GitDriver {
    async fn is_ancestor(&self, cwd: &Path, ancestor: &str, descendant: &str) -> Result<bool> {
        let exec = Exec::new(
            "GitVcsDriver.resolvePublishedBranchRef.isAncestor",
            cwd,
            ["merge-base", "--is-ancestor", ancestor, descendant],
        )
        .allow_failure();
        Ok(self.run_git(exec).await?.exit_code == 0)
    }

    /// The remote-tracking ref `branch` was last pushed to. Deleting a branch
    /// also drops its `pushRemote`, so every remote is asked. The newest tip
    /// wins; of tips that went apart the first, the push remote's before the
    /// primary's.
    pub async fn resolve_published_branch_ref(
        &self,
        cwd: &Path,
        branch: &str,
    ) -> Result<Option<String>> {
        let push = { self.configured_push_remote(cwd, branch).await }.unwrap_or(None);
        let primary = self.primary_remote_of_any(cwd).await.unwrap_or(None);
        let remotes = self.remote_names(cwd).await?;
        let mut names: Vec<String> = Vec::new();
        let first = push.iter().chain(&primary);
        for remote in first.filter(|it| remotes.contains(it)).chain(&remotes) {
            for name in [branch, &publish_name(branch, remote)] {
                let name = format!("refs/remotes/{remote}/{name}");
                if !names.contains(&name) {
                    names.push(name);
                }
            }
        }
        let mut published: Option<String> = None;
        for name in names {
            let commit = format!("{name}^{{commit}}");
            let exec = Exec::new(
                "GitVcsDriver.resolvePublishedBranchRef.hasCommit",
                cwd,
                ["rev-parse", "--verify", "--quiet", &commit],
            )
            .allow_failure();
            if self.run_git(exec).await?.exit_code != 0 {
                continue;
            }
            let is_newer = match &published {
                None => true,
                Some(known) => {
                    !self.is_ancestor(cwd, &name, known).await?
                        && self.is_ancestor(cwd, known, &name).await?
                }
            };
            if is_newer {
                published = Some(name);
            }
        }
        Ok(published)
    }

    /// How to check `branch` out again at `path`: as it is here, else as it was
    /// pushed, else anew from what the project has checked out or the remote's
    /// default branch. `None` when there is no commit to start from. Nothing is
    /// fetched.
    pub async fn recreated_worktree(
        &self,
        cwd: &Path,
        branch: &str,
        path: &str,
    ) -> Result<Option<NewWorktree>> {
        let start = |ref_name: String, base_ref_name: Option<String>| {
            Some(NewWorktree {
                cwd: cwd.to_owned(),
                ref_name,
                new_ref_name: Some(branch.to_owned()),
                base_ref_name,
                path: Some(path.to_owned()),
            })
        };
        let branches = self.list_local_branch_names(cwd).await?;
        if branches.iter().any(|name| name == branch) {
            return Ok(Some(NewWorktree {
                new_ref_name: None,
                ..start(branch.to_owned(), None).unwrap_or_default()
            }));
        }
        let remote = self.primary_remote_of_any(cwd).await.unwrap_or(None);
        if let Some(pushed) = self.resolve_published_branch_ref(cwd, branch).await? {
            return Ok(start(pushed, None));
        }
        if let Some(current) = self.current_branch(cwd).await? {
            let name = format!("refs/heads/{current}");
            if self.has_commit(cwd, &name).await? {
                return Ok(start(name.clone(), Some(name)));
            }
        }
        if let Some(remote) = remote {
            let head = format!("refs/remotes/{remote}/HEAD");
            if self.has_commit(cwd, &head).await? {
                // The commit, so that the branch does not track the default one.
                let at = self.resolve_remote_tracking_commit(cwd, "HEAD", &remote);
                return Ok(start(at.await?.commit_sha, Some(head)));
            }
        }
        let has_head = self.has_commit(cwd, "HEAD").await?;
        Ok(has_head.then(|| start("HEAD".to_owned(), None)).flatten())
    }

    /// Fills the submodules of a worktree whose creation was cut short.
    pub async fn update_worktree_submodules(
        &self,
        worktree: &Path,
        settings: &WorktreeSettings,
    ) -> Result<()> {
        self.update_submodules(worktree, settings, None).await
    }
}
