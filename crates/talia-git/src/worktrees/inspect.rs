//! What a cleanup looks at before it removes a worktree nobody asked about
//! (`localChangesReason`, `branchChanged` and `worktreePathReason` of
//! `storageCleanup.ts`). In doubt the worktree stays.

use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::core::Exec;
use crate::driver::{GitDriver, resolve_path, strip_newline};
use crate::error::Result;
use crate::process::Env;

const OPERATION: &str = "GitDriver.inspectWorktree";
const TIMEOUT: Duration = Duration::from_secs(60);
const LIST_MAX_BYTES: usize = 64 * 1024 * 1024;

/// In a worktree's git folder while something is only half done there.
const OPERATIONS: [&str; 7] = [
    "rebase-merge",
    "rebase-apply",
    "MERGE_HEAD",
    "MERGE_AUTOSTASH",
    "CHERRY_PICK_HEAD",
    "REVERT_HEAD",
    "BISECT_LOG",
];

/// Why a worktree has to stay, or the commit that is checked out in it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WorktreeState {
    Keep(String),
    Clean { head: String },
}

async fn present(path: PathBuf) -> bool {
    tokio::fs::try_exists(path).await.unwrap_or(true)
}

impl GitDriver {
    /// `worktree` is the real path of a folder that should be a linked worktree
    /// on `branch`. An error means that it is not known.
    pub async fn inspect_worktree(
        &self,
        worktree: &Path,
        branch: &str,
        keep_ignored_files: bool,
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
        for operation in OPERATIONS {
            if present(admin.join(operation)).await {
                return keep("repository or branch changed");
            }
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

        let unsaved = self.unsaved_work(worktree).await?;
        if unsaved.uncommitted > 0 {
            let files = match unsaved.uncommitted {
                1 => "1 file".to_owned(),
                count => format!("{count} files"),
            };
            return Ok(WorktreeState::Keep(format!(
                "has uncommitted changes ({files})"
            )));
        }
        if unsaved.unreachable > 0 {
            return keep("has commits that are on no branch");
        }
        // `assume-unchanged` (small letters) and `skip-worktree` (`S`). What a
        // sparse checkout leaves out is not there.
        let tracked = git(&["ls-files", "-v", "-z"]).await?;
        for entry in tracked.split('\0') {
            let (Some(tag), Some(file)) = (entry.chars().next(), entry.get(2..)) else {
                continue;
            };
            let unchecked = tag == 'S' || tag.is_ascii_lowercase();
            let found = async || tokio::fs::symlink_metadata(worktree.join(file)).await;
            if unchecked && found().await.is_ok() {
                return Ok(WorktreeState::Keep(format!(
                    "has files that git status does not check ({file})"
                )));
            }
        }
        let modules = tokio::fs::symlink_metadata(admin.join("modules")).await;
        if modules.is_ok() {
            return keep("has submodules");
        }
        let staged = git(&["ls-files", "--stage", "-z"]).await?;
        let links = staged
            .split('\0')
            .filter(|entry| entry.starts_with("160000 "));
        for (_, submodule) in links.filter_map(|entry| entry.split_once('\t')) {
            if present(worktree.join(submodule).join(".git")).await {
                return keep("has submodules");
            }
        }
        if keep_ignored_files {
            let args = [
                "status",
                "--porcelain",
                "-z",
                "--ignored=traditional",
                "--untracked-files=normal",
            ];
            let all = git(&args).await?;
            let ignored = all
                .split('\0')
                .filter_map(|entry| entry.strip_prefix("!! "));
            let own = ignored
                .map(|file| file.trim_end_matches('/'))
                .find(|file| !file.split('/').any(|part| part == "node_modules"));
            if let Some(file) = own {
                return Ok(WorktreeState::Keep(format!("has ignored files ({file})")));
            }
        }
        Ok(WorktreeState::Clean { head })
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
