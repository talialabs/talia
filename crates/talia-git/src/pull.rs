//! `git pull --ff-only` of the checked-out branch (`pullCurrentBranch`).

use std::path::Path;
use std::time::Duration;

use talia_contracts_rpc::{GitRefName, VcsPullResult, VcsPullResultStatus};

use crate::core::{Exec, Ran, classify_git_failure};
use crate::driver::GitDriver;
use crate::error::{Error, GitCommandError, Result};
use crate::text::ascii_trim;
use crate::worktrees::{fetch_failure_detail, is_ref_lock_failure};

const OPERATION: &str = "GitVcsDriver.pullCurrentBranch";
const PULL: &str = "GitVcsDriver.pullCurrentBranch.pull";
/// How long a fast-forward nobody asked for may take, hooks and filters too.
const UNASKED_MERGE: Duration = Duration::from_secs(5 * 60);

impl GitDriver {
    async fn head_commit(&self, cwd: &Path, operation: &'static str) -> Result<String> {
        let exec = Exec::new(operation, cwd, ["rev-parse", "HEAD"]).allow_failure();
        Ok(talia_prims::js::trim(&self.stdout(exec).await?).to_owned())
    }

    /// Fast-forwards the checked-out branch to what was last fetched of its
    /// upstream, for a pull nobody asked for. Unlike `git pull` it asks no
    /// remote, puts no changes aside and overwrites no ignored file.
    pub async fn fast_forward_to_upstream(&self, cwd: &Path) -> Result<()> {
        let args = [
            "merge",
            "--ff-only",
            "--no-autostash",
            "--no-overwrite-ignore",
            "@{upstream}",
        ];
        let exec = Exec::new("GitDriver.fastForwardToUpstream", cwd, args)
            .stable()
            .truncate()
            .timeout(UNASKED_MERGE);
        let merged = self.run_git(exec).await;
        self.invalidate_refs(cwd).await;
        merged.map(drop)
    }

    async fn run_pull(&self, cwd: &Path, args: &[&str]) -> Result<Ran> {
        // A deadline would kill git in the middle of a checkout, and a long
        // diffstat must not fail a pull that git applied.
        let exec = Exec::new(PULL, cwd, args)
            .stable()
            .no_timeout()
            .truncate()
            .allow_failure();
        self.run_git(exec).await
    }

    /// Fast-forwards the checked-out branch to its upstream.
    pub async fn pull_current_branch(&self, cwd: &Path) -> Result<VcsPullResult> {
        let pulled = self.pull_inner(cwd).await;
        self.invalidate_refs(cwd).await;
        pulled
    }

    async fn pull_inner(&self, cwd: &Path) -> Result<VcsPullResult> {
        let refuse = |detail: &str| GitCommandError {
            argument_count: Some(2),
            ..GitCommandError::new(OPERATION, "git", cwd, detail)
        };
        let (branch, upstream) = tokio::join!(
            self.head_branch(cwd),
            self.upstream_and_origin_default(cwd, None)
        );
        let mut upstream = upstream?.0;
        let Some(branch) = branch? else {
            return Err(refuse("Cannot pull from detached HEAD.").into());
        };
        let remote_key = format!("branch.{branch}.remote");
        let merge_key = format!("branch.{branch}.merge");
        let remote = self.read_config(cwd, &remote_key).await?;
        if upstream.is_none() {
            // The tracking ref can be missing, and the pull then fetches it.
            let merge = self.read_config(cwd, &merge_key).await?;
            let merge = merge
                .as_deref()
                .map(|name| name.strip_prefix("refs/heads/").unwrap_or(name))
                .filter(|name| !name.is_empty());
            upstream = match (remote.as_deref(), merge) {
                (Some("."), Some(merge)) => Some(merge.to_owned()),
                (Some(remote), Some(merge)) => Some(format!("{remote}/{merge}")),
                _ => None,
            };
        }
        let Some(upstream) = upstream else {
            return Err(refuse(
                "Current branch has no upstream configured. Push with upstream first.",
            )
            .into());
        };
        if let Some(remote) = &remote {
            // Its locks on the refs would fail the pull's own fetch.
            self.finish_status_fetch(cwd, remote).await?;
        }
        let before = self
            .head_commit(cwd, "GitVcsDriver.pullCurrentBranch.beforeSha")
            .await?;
        let mut argument_count = 2;
        let mut ran = self.run_pull(cwd, &["pull", "--ff-only"]).await?;
        if ran.exit_code != 0 && is_ref_lock_failure(&ran.stderr) {
            // A full fetch can fail on the lock of a branch that does not
            // matter here, so once more with the upstream alone, unless HEAD
            // has moved.
            let merges = Exec::new(
                "GitVcsDriver.pullCurrentBranch.mergeRefs",
                cwd,
                ["config", "--get-all", &merge_key],
            )
            .allow_failure();
            let merges = self.stdout(merges).await?;
            let merges: Vec<&str> = ascii_trim(&merges)
                .split('\n')
                .filter(|name| !name.is_empty())
                .collect();
            let now = self.head_branch(cwd).await?;
            let commit = self
                .head_commit(cwd, "GitVcsDriver.pullCurrentBranch.currentSha")
                .await?;
            if let (Some(remote), [merge]) = (&remote, merges.as_slice())
                && now.as_deref() == Some(branch.as_str())
                && commit == before
            {
                argument_count = 5;
                ran = self
                    .run_pull(cwd, &["pull", "--ff-only", "--", remote, merge])
                    .await?;
            }
        }
        if ran.exit_code != 0 {
            let detail = fetch_failure_detail(&ran.stderr).unwrap_or("git pull failed");
            return Err(GitCommandError {
                reason: classify_git_failure(&ran.stderr),
                ..ran.failure(PULL, cwd, argument_count, detail)
            }
            .into());
        }
        let after = self
            .head_commit(cwd, "GitVcsDriver.pullCurrentBranch.afterSha")
            .await?;
        let name = |name: String| {
            GitRefName::new(name).map_err(|error| {
                Error::from(GitCommandError::new(
                    PULL,
                    "git pull",
                    cwd,
                    error.to_string(),
                ))
            })
        };
        Ok(VcsPullResult {
            status: if !before.is_empty() && before == after {
                VcsPullResultStatus::SkippedUpToDate
            } else {
                VcsPullResultStatus::Pulled
            },
            ref_name: name(branch)?,
            upstream_ref: Some(name(upstream)?),
        })
    }
}
