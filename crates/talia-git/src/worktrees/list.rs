//! The worktrees of a repository that are safe to open: each listed folder is
//! probed, since a registration can outlive its checkout.

use std::path::{Path, PathBuf};
use std::time::Duration;

use tokio::task::JoinSet;

use crate::core::Exec;
use crate::driver::{GitDriver, resolve_path};
use crate::error::{Error, Result};

const LIST_MAX_BYTES: usize = 16 * 1024 * 1024;
const PROBE_TIMEOUT: Duration = Duration::from_secs(5);
const PROBE_PREFIX: &str = "false\ntrue\n";
const PROBE_FLAGS: [&str; 3] = ["--show-toplevel", "--git-common-dir", "--absolute-git-dir"];

async fn canonical(path: &Path) -> Option<PathBuf> {
    tokio::fs::canonicalize(path).await.ok()
}

impl GitDriver {
    /// The output of a `rev-parse` of a folder that is inside a work tree.
    async fn probe_layout(&self, folder: &Path, flags: &[&str]) -> Option<String> {
        let mut args = vec!["rev-parse", "--is-inside-git-dir", "--is-inside-work-tree"];
        args.extend(flags);
        let exec =
            Exec::new("GitVcsDriver.validateWorktreePath", folder, args).timeout(PROBE_TIMEOUT);
        let ran = self.run_git(exec).await.ok()?;
        if ran.stdout_truncated {
            return None;
        }
        let rest = ran.stdout.strip_prefix(PROBE_PREFIX)?;
        rest.strip_suffix('\n').map(str::to_owned)
    }

    async fn is_usable_worktree(&self, worktree: &Path, main: bool, common: &Path) -> Option<bool> {
        let physical = canonical(worktree).await?;
        let layout = self.probe_layout(&physical, &PROBE_FLAGS).await?;
        let mut paths: Vec<String> = layout.split('\n').map(str::to_owned).collect();
        // A newline inside a path breaks the framing; ask for each on its own.
        if paths.len() > PROBE_FLAGS.len() {
            paths.clear();
            for flag in PROBE_FLAGS {
                paths.push(self.probe_layout(&physical, &[flag]).await?);
            }
        }
        let [root, common_output, git_dir] = paths.as_slice() else {
            return Some(false);
        };
        if common_output.is_empty()
            || !Path::new(root).is_absolute()
            || !Path::new(git_dir).is_absolute()
            || paths.join("\n") != layout
            || canonical(Path::new(root)).await? != physical
        {
            return Some(false);
        }
        let candidate = resolve_path(&physical, common_output);
        let candidate = canonical(&candidate).await.unwrap_or(candidate);
        if candidate != common {
            return Some(false);
        }
        let admin = canonical(Path::new(git_dir)).await?;
        if main {
            return Some(admin == common);
        }
        // A linked worktree must be pointed back at by its own admin folder.
        if admin.parent() != Some(&common.join("worktrees")) {
            return Some(false);
        }
        let gitdir = tokio::fs::read_to_string(admin.join("gitdir")).await.ok()?;
        let gitdir = gitdir.strip_suffix('\n').unwrap_or(&gitdir);
        let gitdir = gitdir.strip_suffix('\r').unwrap_or(gitdir);
        let registered = resolve_path(&admin, gitdir);
        if registered.file_name() != Some(".git".as_ref()) {
            return Some(false);
        }
        Some(canonical(registered.parent()?).await? == physical)
    }

    /// The folders of the repository's worktrees, in git's order.
    pub async fn list_worktree_paths(&self, cwd: &Path) -> Result<Vec<PathBuf>> {
        const OPERATION: &str = "GitVcsDriver.listWorktreePaths";
        const ARGS: [&str; 3] = ["worktree", "list", "--porcelain"];
        let exec = Exec::new(OPERATION, cwd, ARGS.into_iter().chain(["-z"]))
            .max_output(LIST_MAX_BYTES)
            .truncate()
            .allow_failure();
        let mut ran = self.run_git(exec).await?;
        if ran.exit_code != 0 {
            // Git before 2.36 has no `-z` here.
            let exec = Exec::new(OPERATION, cwd, ARGS)
                .max_output(LIST_MAX_BYTES)
                .truncate();
            ran = self.run_git(exec).await?;
            ran.stdout = ran.stdout.replace('\n', "\0");
        }
        if ran.stdout_truncated {
            return Ok(Vec::new());
        }
        let candidates: Vec<(PathBuf, bool)> = ran
            .stdout
            .split("\0\0")
            .enumerate()
            .filter_map(|(index, record)| {
                let mut fields = record.split('\0');
                let path = fields.next()?.strip_prefix("worktree ")?;
                if fields.any(|f| f == "bare" || f == "prunable" || f.starts_with("prunable ")) {
                    return None;
                }
                let path = Path::new(path);
                path.is_absolute()
                    .then(|| (resolve_path(path, ""), index == 0))
            })
            .collect();
        if candidates.is_empty() {
            return Ok(Vec::new());
        }
        let Some(common) = self.common_dir(cwd).await? else {
            return Ok(Vec::new());
        };
        let mut probes = JoinSet::new();
        for (index, (path, main)) in candidates.into_iter().enumerate() {
            let (driver, common) = (self.clone(), common.clone());
            probes.spawn(async move {
                let usable = driver.is_usable_worktree(&path, main, &common).await;
                (index, usable == Some(true), path)
            });
        }
        let mut found = probes.join_all().await;
        if self.vcs.cancel.is_cancelled() {
            return Err(Error::Cancelled);
        }
        found.sort_by_key(|(index, ..)| *index);
        Ok(found
            .into_iter()
            .filter_map(|(_, usable, path)| usable.then_some(path))
            .collect())
    }
}
