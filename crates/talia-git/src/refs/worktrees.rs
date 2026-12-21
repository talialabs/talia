//! Which worktree holds each branch (`readWorktreeBranchPaths`).

use std::collections::HashMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use crate::core::Exec;
use crate::driver::{GitDriver, resolve_path};
use crate::error::Result;

const LIST_MAX_BYTES: usize = 16 * 1024 * 1024;

pub(crate) struct WorktreeBranches {
    pub paths: HashMap<String, PathBuf>,
    /// Changes when the branches or their folders do.
    pub stamp: String,
}

/// The listed branches, and the folders that are detached.
fn parse(output: &str) -> (Vec<(String, String)>, Vec<String>) {
    let mut branches: Vec<(String, String)> = Vec::new();
    let mut detached_paths = Vec::new();
    let (mut path, mut branch) = (None, None);
    let (mut detached, mut prunable) = (false, false);
    // The closing empty field flushes the last record.
    for field in output.split('\0').chain([""]) {
        if field.is_empty() {
            if let Some(path) = path.take()
                && !prunable
            {
                if let Some(branch) = branch.take() {
                    branches.push((branch, path));
                } else if detached {
                    detached_paths.push(path);
                }
            }
            (branch, detached, prunable) = (None, false, false);
        } else if let Some(found) = field.strip_prefix("worktree ") {
            path = Some(found.to_owned());
        } else if let Some(found) = field.strip_prefix("branch refs/heads/") {
            branch = Some(found.to_owned());
        } else if field == "detached" {
            detached = true;
        } else if field == "prunable" || field.starts_with("prunable ") {
            prunable = true;
        }
    }
    (branches, detached_paths)
}

async fn read_trimmed(file: &Path) -> String {
    tokio::fs::read(file)
        .await
        .map(|bytes| talia_prims::js::trim(&String::from_utf8_lossy(&bytes)).to_owned())
        .unwrap_or_default()
}

/// The branch a detached worktree is rebasing or bisecting, which git keeps in
/// use as if it were checked out.
pub(crate) async fn operation_branch(worktree: &Path) -> Option<String> {
    let dot_git = worktree.join(".git");
    let git_file = read_trimmed(&dot_git).await;
    let git_dir = match git_file.strip_prefix("gitdir: ") {
        Some(target) => resolve_path(worktree, target),
        None => dot_git,
    };
    for state in ["rebase-merge", "rebase-apply"] {
        let head = read_trimmed(&git_dir.join(state).join("head-name")).await;
        if let Some(branch) = head.strip_prefix("refs/heads/") {
            return Some(branch.to_owned());
        }
    }
    Some(read_trimmed(&git_dir.join("BISECT_START")).await).filter(|branch| !branch.is_empty())
}

impl GitDriver {
    /// `None` when git cannot list the worktrees.
    pub(crate) async fn worktree_branches(
        &self,
        common_dir: &Path,
    ) -> Result<Option<WorktreeBranches>> {
        const OPERATION: &str = "GitVcsDriver.readWorktreeBranchPaths";
        let cwd = Self::folder_of(common_dir);
        let list = |null: bool| {
            let mut args: Vec<OsString> = vec!["--git-dir".into(), common_dir.into()];
            args.extend(["worktree", "list", "--porcelain"].map(Into::into));
            if null {
                args.push("-z".into());
            }
            Exec::new(OPERATION, cwd, args)
                .allow_failure()
                .max_output(LIST_MAX_BYTES)
        };
        let mut ran = self.run_git(list(true)).await?;
        if ran.exit_code != 0 {
            // Git before 2.36 has no `-z` here.
            ran = self.run_git(list(false)).await?;
            ran.stdout = ran.stdout.replace('\n', "\0");
        }
        if ran.exit_code != 0 {
            return Ok(None);
        }
        let (mut entries, detached) = parse(&ran.stdout);
        for path in detached {
            if let Some(branch) = operation_branch(Path::new(&path)).await {
                entries.push((branch, path));
            }
        }
        // Without core.worktree, git reports a separate git dir as the main checkout.
        let git_dir = resolve_path(common_dir, "");
        let mut existing = Vec::new();
        for (branch, path) in entries {
            let path = resolve_path(Path::new(&path), "");
            if path != git_dir && tokio::fs::metadata(&path).await.is_ok() {
                existing.push((branch, path));
            }
        }
        let mut lines: Vec<String> = existing
            .iter()
            .map(|(branch, path)| serde_json::json!([branch, path.to_string_lossy()]).to_string())
            .collect();
        lines.sort_by_cached_key(|line| line.encode_utf16().collect::<Vec<u16>>());
        Ok(Some(WorktreeBranches {
            paths: existing.into_iter().collect(),
            stamp: lines.join("\n"),
        }))
    }
}
