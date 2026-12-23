//! Whether the commits of a worktree are elsewhere (`cleanWorktrees` of
//! `storageCleanup.ts`, from `if (!eligible)` on): all on the default branch,
//! also as the same changes under other names, or in a pull request that was
//! merged into it with exactly them. The branch itself always stays, so a wrong
//! answer here loses no commit.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use talia_git::{RemoteStatusOptions, ShippedRef};
use talia_kernel::{BranchHead, ShippedRule, UnneededWorktree};

use super::{Services, Stop, failed, git_failed};

/// The default branch of a repository, fetched, or why it could not be.
type Fetched = Result<Option<ShippedRef>, String>;

/// What the running sweep asked of remotes. A failure is remembered too, so
/// that a broken repository costs one try per sweep.
#[derive(Default)]
pub(crate) struct Fetches(tokio::sync::Mutex<(u64, HashMap<PathBuf, Fetched>)>);

fn is_commit(name: &str) -> bool {
    (40..=64).contains(&name.len()) && name.bytes().all(|byte| byte.is_ascii_hexdigit())
}

impl Services {
    /// What the repository shipped, as its remote has it now.
    async fn shipped_ref(&self, request: &UnneededWorktree) -> Fetched {
        let root = Path::new(&request.project_root);
        let mut fetches = self.fetches.0.lock().await;
        if fetches.0 != request.sweep {
            *fetches = (request.sweep, HashMap::new());
        }
        if let Some(known) = fetches.1.get(root) {
            return known.clone();
        }
        let fetched = self.fetch_shipped(root).await;
        fetches.1.insert(root.to_owned(), fetched.clone());
        fetched
    }

    async fn fetch_shipped(&self, root: &Path) -> Fetched {
        let git = &self.workflow.git;
        let first_line = |error| match git_failed(error) {
            Stop::Failed(reason) | Stop::Kept(reason) => reason,
            Stop::NotShipped(reason) => reason.unwrap_or_default(),
        };
        let mut found = git.shipped_ref(root).await.map_err(first_line)?;
        if found.is_none() {
            found = git.shipped_ref_of_remote(root).await.map_err(first_line)?;
        }
        if let Some((remote, branch)) = found.as_ref().and_then(|found| found.remote.as_ref()) {
            let is_there = git.fetch_remote_branch(root, remote, branch).await;
            if !is_there.map_err(first_line)? {
                return Err(format!("{remote} has no branch {branch}"));
            }
        }
        Ok(found)
    }

    /// Which of the rules says that the commits are elsewhere.
    pub(super) async fn shipped_by(
        &self,
        real: &Path,
        request: &UnneededWorktree,
        head: &str,
        rule: ShippedRule,
    ) -> Result<String, Stop> {
        let git = &self.workflow.git;
        let base = self.shipped_ref(request).await.map_err(Stop::Failed)?;
        let Some(base) = base else {
            let reason = "default branch is unavailable".to_owned();
            return Err(Stop::NotShipped(Some(reason)));
        };
        let integrated = git.is_integrated(real, head, &base.name).await;
        let integrated = integrated.map_err(git_failed)?;
        let Some((_, default)) = &base.remote else {
            if rule.unchanged && integrated {
                return Ok("no commits beyond the project branch".to_owned());
            }
            return Err(Stop::NotShipped(match (rule.unchanged, integrated) {
                (true, true) => None,
                (true, false) => Some("has commits beyond the project branch".to_owned()),
                (false, _) => {
                    Some("no remote is configured for merged-worktree cleanup".to_owned())
                }
            }));
        };
        if rule.unchanged && integrated {
            return Ok("no commits beyond the default branch".to_owned());
        }
        if !rule.merged {
            return Err(Stop::NotShipped(None));
        }
        // A subagent's branch has no pull request of its own.
        if integrated && request.finished_for.is_some() {
            return Ok("work is on the default branch".to_owned());
        }
        if self.is_merged(real, request, default, integrated).await? {
            return Ok("pull request was merged".to_owned());
        }
        for parent in request.finished_for.iter().flatten() {
            if self.is_shipped_through(real, head, parent, default).await? {
                return Ok("parent's pull request was merged".to_owned());
            }
        }
        Err(Stop::NotShipped(None))
    }

    /// Whether the pull request of the worktree's own branch was merged, with
    /// this commit or when the default branch has the commits anyway.
    async fn is_merged(
        &self,
        real: &Path,
        request: &UnneededWorktree,
        default: &str,
        integrated: bool,
    ) -> Result<bool, Stop> {
        let options = RemoteStatusOptions {
            refresh_upstream: false,
            ..RemoteStatusOptions::default()
        };
        let git = &self.workflow.git;
        let details = git.status_details_remote(real, options).await;
        let details = details.map_err(git_failed)?;
        let branch = request.branch.as_str();
        if details.branch.as_deref() != Some(branch)
            || details.is_default_branch
            || branch == default
        {
            return Ok(false);
        }
        let asked = BranchHead {
            cwd: &real.to_string_lossy(),
            branch,
            upstream_ref: details.upstream_ref.as_deref(),
            default_branch: Some(default),
            is_default_branch: false,
        };
        let found = self.workflow.pull_request_of_branch(asked).await;
        let Some(found) = found.map_err(failed)? else {
            return Ok(false);
        };
        let is_merged = found.pr.is_some_and(|pr| pr["state"] == "merged");
        Ok(found.shipped || (is_merged && integrated))
    }

    /// Whether the pull request of `parent` was merged into the default branch
    /// with this commit in it. A squash or a rebase leaves a subagent's commits
    /// off that branch.
    async fn is_shipped_through(
        &self,
        real: &Path,
        head: &str,
        parent: &str,
        default: &str,
    ) -> Result<bool, Stop> {
        let cwd = real.to_string_lossy();
        let asked = BranchHead {
            cwd: &cwd,
            branch: parent,
            upstream_ref: None,
            default_branch: Some(default),
            is_default_branch: parent == default,
        };
        let found = self.workflow.pull_request_of_branch(asked).await;
        let Some(found) = found.map_err(failed)? else {
            return Ok(false);
        };
        let is = |field: &str, value: &str| found.pr.as_ref().is_some_and(|pr| pr[field] == value);
        let Some(merged) = found.head_sha.as_deref().filter(|name| is_commit(name)) else {
            return Ok(false);
        };
        if !is("state", "merged") || !is("baseRef", default) {
            return Ok(false);
        }
        let git = &self.workflow.git;
        let shipped = git.is_contained(real, head, merged).await;
        shipped.map_err(git_failed)
    }
}
