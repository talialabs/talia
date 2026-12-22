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
const TIMEOUT: Duration = Duration::from_secs(60);

/// Why a worktree has to stay, or the commit that is checked out in it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WorktreeState {
    Keep(String),
    Clean { head: String },
}

impl GitDriver {
    /// `worktree` is the real path of a folder that should be a linked worktree
    /// on `branch`. Whether work in it would be lost is not asked here:
    /// [`GitDriver::unsaved_work`]. An error means that it is not known.
    pub async fn inspect_worktree(&self, worktree: &Path, branch: &str) -> Result<WorktreeState> {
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
        if at.exit_code != 0 || on != Some(branch) {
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
        let mut ignored = all.split('\0').filter(|entry| !entry.is_empty());
        let own = ignored.find(|entry| !is_dependencies(entry));
        Ok(own.map(|entry| entry.trim_end_matches('/').to_owned()))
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

    /// The ref with what the repository is known to have shipped: its remote's
    /// default branch, or without any remote the branch that is checked out.
    pub async fn shipped_ref(&self, cwd: &Path) -> Result<Option<ShippedRef>> {
        if let Some(remote) = self.primary_remote(cwd).await? {
            let branch = self.default_branch_of(cwd, &remote, None).await?;
            return Ok(branch.map(|branch| ShippedRef {
                name: format!("refs/remotes/{remote}/{branch}"),
                is_remote: true,
            }));
        }
        let exec = Exec::new(OPERATION, cwd, ["remote"]);
        if !strip_newline(&self.stdout(exec).await?).is_empty() {
            return Ok(None);
        }
        let head = Exec::new(OPERATION, cwd, ["symbolic-ref", "--quiet", "HEAD"]).allow_failure();
        let head = self.run_git(head).await?;
        Ok((head.exit_code == 0).then(|| ShippedRef {
            name: strip_newline(&head.stdout).to_owned(),
            is_remote: false,
        }))
    }
}

/// See [`GitDriver::shipped_ref`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShippedRef {
    pub name: String,
    pub is_remote: bool,
}
