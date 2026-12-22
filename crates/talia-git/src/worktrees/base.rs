//! Where a new worktree can start (`GitWorkflowService.hasCommit`,
//! `hasRefNamed`, `ThreadLaunchService.worktreeFallbackBase`).

use std::path::Path;

use super::remote::RemoteBranch;
use crate::core::Exec;
use crate::driver::GitDriver;
use crate::error::Result;
use talia_prims::js::trim as js_trim;

/// What a worktree starts from, and the ref to remember as its base.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorktreeStart {
    pub start_ref: String,
    pub base_ref_name: String,
}

impl WorktreeStart {
    fn at(name: &str) -> Self {
        Self {
            start_ref: name.to_owned(),
            base_ref_name: name.to_owned(),
        }
    }
}

impl GitDriver {
    /// Whether `name` stands for a commit.
    pub async fn has_commit(&self, cwd: &Path, name: &str) -> Result<bool> {
        let commit = format!("{name}^{{commit}}");
        let exec = Exec::new(
            "GitWorkflowService.hasCommit",
            cwd,
            ["rev-parse", "--verify", &commit],
        )
        .allow_failure();
        Ok(self.run_git(exec).await?.exit_code == 0)
    }

    /// Whether any ref ends in `name`.
    pub async fn has_ref_named(&self, cwd: &Path, name: &str) -> Result<bool> {
        // Pattern characters would widen the match.
        if name.contains(['*', '?', '[', '\\']) {
            return Ok(false);
        }
        let pattern = format!("refs/**/{name}");
        let exec = Exec::new(
            "GitWorkflowService.hasRefNamed",
            cwd,
            ["for-each-ref", "--count=1", "--format=%(refname)", &pattern],
        );
        Ok(!js_trim(&self.stdout(exec).await?).is_empty())
    }

    /// Where to start when the recorded base is gone: the remote's default
    /// branch, else what is checked out. `remote` is the base's own remote, if
    /// that is known. `None` without any commit.
    pub async fn worktree_fallback_base(
        &self,
        cwd: &Path,
        remote: Option<&str>,
    ) -> Result<Option<WorktreeStart>> {
        let remote = match remote {
            Some(remote) => Some(remote.to_owned()),
            None => self.primary_remote(cwd).await.unwrap_or(None),
        };
        if let Some(remote) = remote
            && let Some(branch) = self.default_branch_of(cwd, &remote, None).await?
        {
            let target = RemoteBranch {
                remote: remote.clone(),
                branch: branch.clone(),
            };
            match self
                .fetch_worktree_base_commit(cwd, &branch, Some(target))
                .await
            {
                Ok(Some(base)) => {
                    return Ok(Some(WorktreeStart {
                        start_ref: base.commit_sha,
                        base_ref_name: format!("refs/remotes/{}", base.remote_ref_name),
                    }));
                }
                // The branch is gone and its tracking ref is stale.
                Ok(None) => {}
                Err(error) if error.is_cancelled() => return Err(error),
                Err(_) => {
                    let tracking = format!("refs/remotes/{remote}/{branch}");
                    if self.has_commit(cwd, &tracking).await? {
                        return Ok(Some(WorktreeStart::at(&tracking)));
                    }
                }
            }
        }
        if let Some(branch) = self.current_branch(cwd).await? {
            return Ok(Some(WorktreeStart::at(&branch)));
        }
        Ok(self
            .has_commit(cwd, "HEAD")
            .await?
            .then(|| WorktreeStart::at("HEAD")))
    }
}
