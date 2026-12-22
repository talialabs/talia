//! What a cleanup looks at before it removes a worktree nobody asked about
//! (`localChangesReason`, `branchChanged` and `worktreePathReason` of
//! `storageCleanup.ts`). In doubt the worktree stays.

use std::path::Path;
use std::time::Duration;

use crate::core::Exec;
use crate::driver::{GitDriver, resolve_path, strip_newline};
use crate::error::Result;
use crate::process::Env;
use crate::worktrees::unsaved::{LIST_MAX_BYTES, NO_MONITOR, present};

const OPERATION: &str = "GitDriver.inspectWorktree";
const LS_REMOTE_TIMEOUT: Duration = Duration::from_secs(20);
const TIMEOUT: Duration = Duration::from_secs(60);

/// Why a worktree has to stay, or the commit that is checked out in it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WorktreeState {
    Keep(String),
    Clean { head: String },
}

impl GitDriver {
    /// `worktree` is the real path of a folder that should be a linked worktree
    /// on `branch`, or on any. Whether work in it would be lost is not asked here:
    /// [`GitDriver::unsaved_work`]. An error means that it is not known.
    pub async fn inspect_worktree(
        &self,
        worktree: &Path,
        branch: Option<&str>,
    ) -> Result<WorktreeState> {
        let keep = |reason: &str| Ok(WorktreeState::Keep(reason.to_owned()));
        let git_file = tokio::fs::symlink_metadata(worktree.join(".git")).await;
        if !git_file.is_ok_and(|found| found.is_file()) {
            return keep("not a linked worktree");
        }
        // Bound, so that no repository around the folder answers for it.
        let env = Env::from([
            ("GIT_DIR".into(), worktree.join(".git").into_os_string()),
            ("GIT_WORK_TREE".into(), worktree.into()),
        ]);
        let git = async |args: &[&str]| {
            let exec = Exec::new(OPERATION, worktree, args)
                .env(&env)
                .stable()
                .max_output(LIST_MAX_BYTES)
                .timeout(TIMEOUT);
            self.stdout(exec).await
        };
        let admin = git(&["rev-parse", "--absolute-git-dir"]).await?;
        let admin = resolve_path(worktree, strip_newline(&admin));
        let common = git(&["rev-parse", "--git-common-dir"]).await?;
        if resolve_path(worktree, strip_newline(&common)) == admin {
            return keep("not a linked worktree");
        }
        if present(admin.join("locked")).await {
            return keep("worktree is locked");
        }
        let at = Exec::new(OPERATION, worktree, ["symbolic-ref", "--quiet", "HEAD"])
            .env(&env)
            .allow_failure();
        let at = self.run_git(at).await?;
        let on = strip_newline(&at.stdout).strip_prefix("refs/heads/");
        if at.exit_code != 0 || on.is_none() || (branch.is_some() && on != branch) {
            return keep("repository or branch changed");
        }
        let args = ["rev-parse", "--verify", "--quiet", "HEAD^{commit}"];
        let head = Exec::new(OPERATION, worktree, args)
            .env(&env)
            .allow_failure();
        let head = self.run_git(head).await?;
        if head.exit_code != 0 {
            return keep("branch ref is missing");
        }
        let head = strip_newline(&head.stdout).to_owned();
        Ok(WorktreeState::Clean { head })
    }

    /// An ignored file or folder that is not itself a `node_modules` folder.
    pub async fn ignored_file(&self, worktree: &Path) -> Result<Option<String>> {
        Ok(self.ignored_files(worktree).await?.into_iter().next())
    }

    /// All of those; a folder with nothing else in it counts once.
    pub async fn ignored_files(&self, worktree: &Path) -> Result<Vec<String>> {
        let env = Env::from([
            ("GIT_DIR".into(), worktree.join(".git").into_os_string()),
            ("GIT_WORK_TREE".into(), worktree.into()),
        ]);
        let args = [
            "ls-files",
            "-z",
            "--others",
            "--ignored",
            "--exclude-standard",
            "--directory",
        ];
        let exec = Exec::new(OPERATION, worktree, NO_MONITOR.iter().chain(&args))
            .env(&env)
            .stable()
            .max_output(LIST_MAX_BYTES)
            .timeout(TIMEOUT);
        let all = self.stdout(exec).await?;
        let is_dependencies =
            |entry: &str| entry == "node_modules/" || entry.ends_with("/node_modules/");
        let ignored = all.split('\0').filter(|entry| !entry.is_empty());
        let own = ignored.filter(|entry| !is_dependencies(entry));
        Ok(own
            .map(|entry| entry.trim_end_matches('/').to_owned())
            .collect())
    }

    /// Whether `reference` has the commit. False without such a ref.
    pub async fn is_contained(&self, cwd: &Path, commit: &str, reference: &str) -> Result<bool> {
        if !self.has_commit(cwd, reference).await? {
            return Ok(false);
        }
        let args = ["merge-base", "--is-ancestor", commit, reference];
        let exec = Exec::new(OPERATION, cwd, args).allow_failure();
        Ok(self.run_git(exec).await?.exit_code == 0)
    }

    /// Whether `reference` has the commits, if only as the same changes: a rebase
    /// or a cherry-pick lands them under other names. Merge commits have no patch
    /// id, so they never count as such.
    pub async fn is_integrated(&self, cwd: &Path, commit: &str, reference: &str) -> Result<bool> {
        if self.is_contained(cwd, commit, reference).await? {
            return Ok(true);
        }
        if !self.has_commit(cwd, reference).await? {
            return Ok(false);
        }
        let range = format!("{reference}...{commit}");
        // One more is enough to know.
        let args = [
            "rev-list",
            "--cherry-pick",
            "--right-only",
            "--max-count=1",
            &range,
        ];
        let left = self
            .run_git(Exec::new(OPERATION, cwd, args).allow_failure())
            .await?;
        Ok(left.exit_code == 0 && left.stdout.trim_ascii().is_empty())
    }

    /// [`Self::shipped_ref`] as the remote says it, for a repository without a
    /// local `HEAD` of its remote: a usual name may be anyone's branch.
    pub async fn shipped_ref_of_remote(&self, cwd: &Path) -> Result<Option<ShippedRef>> {
        let Some(remote) = self.primary_remote(cwd).await? else {
            return Ok(None);
        };
        let args = ["ls-remote", "--symref", "--", &remote, "HEAD"];
        let asked = Exec::new(OPERATION, cwd, args)
            .allow_failure()
            .timeout(LS_REMOTE_TIMEOUT);
        let asked = self.run_git(asked).await?;
        if asked.exit_code != 0 {
            return Ok(None);
        }
        let branch = asked.stdout.lines().find_map(|line| {
            let line = line.strip_prefix("ref: refs/heads/")?;
            line.trim_end_matches('\r').strip_suffix("\tHEAD")
        });
        Ok(branch.map(|branch| ShippedRef::of_remote(&remote, branch)))
    }

    /// The ref with what the repository is known to have shipped: its remote's
    /// default branch, or without any remote the branch that is checked out.
    pub async fn shipped_ref(&self, cwd: &Path) -> Result<Option<ShippedRef>> {
        if let Some(remote) = self.primary_remote(cwd).await? {
            let branch = self.default_branch_of(cwd, &remote, None).await?;
            return Ok(branch.map(|branch| ShippedRef::of_remote(&remote, &branch)));
        }
        let exec = Exec::new(OPERATION, cwd, ["remote"]);
        if !strip_newline(&self.stdout(exec).await?).is_empty() {
            return Ok(None);
        }
        let head = Exec::new(OPERATION, cwd, ["symbolic-ref", "--quiet", "HEAD"]).allow_failure();
        let head = self.run_git(head).await?;
        Ok((head.exit_code == 0).then(|| ShippedRef {
            name: strip_newline(&head.stdout).to_owned(),
            remote: None,
        }))
    }
}

/// See [`GitDriver::shipped_ref`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShippedRef {
    pub name: String,
    /// The remote and its branch, unless it is a branch of the repository.
    pub remote: Option<(String, String)>,
}

impl ShippedRef {
    fn of_remote(remote: &str, branch: &str) -> Self {
        Self {
            name: format!("refs/remotes/{remote}/{branch}"),
            remote: Some((remote.to_owned(), branch.to_owned())),
        }
    }
}
