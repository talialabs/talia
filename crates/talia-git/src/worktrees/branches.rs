//! Renaming and deleting the branch a thread's worktree was made with.

use std::collections::HashSet;
use std::path::Path;
use std::time::Duration;

use crate::core::Exec;
use crate::driver::GitDriver;
use crate::error::{Error, Result};

const BRANCH_LIST_MAX_BYTES: usize = 16 * 1024 * 1024;
const BRANCH_TIMEOUT: Duration = Duration::from_secs(10);

/// The first name no branch blocks: a branch of the same name, one nested
/// under it, or one at a parent of it (which flattens `/` to `-`).
fn available_name(existing: &str, wanted: &str) -> String {
    // Loose refs can live on a case-insensitive filesystem.
    let branches: HashSet<String> = existing
        .split('\n')
        .filter(|name| !name.is_empty())
        .map(str::to_lowercase)
        .collect();
    let mut blocked = branches.clone();
    for branch in &branches {
        for (slash, _) in branch.match_indices('/') {
            blocked.insert(branch[..slash].to_owned());
        }
    }
    let by_parent = wanted
        .match_indices('/')
        .any(|(slash, _)| branches.contains(&wanted[..slash].to_lowercase()));
    let desired = if by_parent {
        wanted.replace('/', "-")
    } else {
        wanted.to_owned()
    };
    let mut candidate = desired.clone();
    let mut suffix = 1;
    while blocked.contains(&candidate.to_lowercase()) {
        candidate = format!("{desired}-{suffix}");
        suffix += 1;
    }
    candidate
}

impl GitDriver {
    pub async fn delete_local_branch(&self, cwd: &Path, name: &str, force: bool) -> Result<()> {
        let done = self.delete_local_branch_inner(cwd, name, force).await;
        self.invalidate_refs(cwd).await;
        done
    }

    async fn delete_local_branch_inner(&self, cwd: &Path, name: &str, force: bool) -> Result<()> {
        let flag = if force { "-D" } else { "-d" };
        let exec = Exec::new(
            "GitVcsDriver.deleteLocalBranch",
            cwd,
            ["branch", flag, "--", name],
        )
        .timeout(BRANCH_TIMEOUT)
        .fallback("git branch delete failed")
        // Under contention git deletes the ref but keeps its config section.
        .writes_shared_config();
        self.run_git(exec).await.map(|_| ())
    }

    /// Renames a branch and returns the name it got, which has a suffix when
    /// `exact` is false and the wanted one is taken.
    pub async fn rename_branch(
        &self,
        cwd: &Path,
        old: &str,
        wanted: &str,
        exact: bool,
    ) -> Result<String> {
        let done = self.rename_branch_inner(cwd, old, wanted, exact).await;
        self.invalidate_refs(cwd).await;
        done
    }

    async fn rename_branch_inner(
        &self,
        cwd: &Path,
        old: &str,
        wanted: &str,
        exact: bool,
    ) -> Result<String> {
        if old == wanted {
            return Ok(wanted.to_owned());
        }
        // Parallel launches often pick one name; choose it under the lock.
        let _lock = match self.common_dir(cwd).await {
            Ok(Some(common)) => Some(self.config_locks.lock(common.as_os_str()).await),
            Err(error) if error.is_cancelled() => return Err(error),
            _ => None,
        };
        let target = if exact {
            wanted.to_owned()
        } else {
            let exec = Exec::new(
                "GitVcsDriver.resolveAvailableBranchName",
                cwd,
                ["for-each-ref", "--format=%(refname:strip=2)", "refs/heads/"],
            )
            .max_output(BRANCH_LIST_MAX_BYTES);
            available_name(&self.stdout(exec).await?, wanted)
        };
        let exec = Exec::new(
            "GitVcsDriver.renameBranch",
            cwd,
            ["branch", "-m", "--", old, &target],
        )
        .timeout(BRANCH_TIMEOUT)
        .fallback("git branch rename failed");
        if let Err(error) = self.run_git(exec).await {
            // Git moves the ref and then fails on a locked config.
            if error.is_cancelled() || !self.was_renamed(cwd, old, &target).await? {
                return Err(error);
            }
            tracing::warn!("renamed the branch but could not move its config entries");
        }
        Ok(target)
    }

    async fn was_renamed(&self, cwd: &Path, old: &str, new: &str) -> Result<bool> {
        let exists = async |name: &str| {
            let full = format!("refs/heads/{name}");
            self.show_ref("GitVcsDriver.branchExists", cwd, &full).await
        };
        match (exists(old).await, exists(new).await) {
            (Ok(old), Ok(new)) => Ok(!old && new),
            (Err(error @ Error::Cancelled), _) | (_, Err(error @ Error::Cancelled)) => Err(error),
            _ => Ok(false),
        }
    }
}
