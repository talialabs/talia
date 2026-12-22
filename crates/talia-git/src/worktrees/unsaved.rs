//! What would be lost with a worktree. Upstream has no such check for a
//! removal that a person asked for; talia does not remove what is only there.

use std::path::Path;
use std::time::Duration;

use crate::core::Exec;
use crate::driver::GitDriver;
use crate::error::Result;
use crate::process::Env;
use talia_prims::js::trim as js_trim;

const OPERATION: &str = "GitDriver.unsavedWork";
const TIMEOUT: Duration = Duration::from_secs(60);
const STATUS_MAX_BYTES: usize = 64 * 1024;

/// What is in a worktree and nowhere else.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct UnsavedWork {
    /// Changed, staged or new files, those in submodules too. Ignored files do
    /// not count.
    pub uncommitted: bool,
    /// Commits that are on no remote and on no other local branch.
    pub unpushed: u64,
}

impl GitDriver {
    /// `worktree` is the top of a worktree. An error means that it is not known.
    pub async fn unsaved_work(&self, worktree: &Path) -> Result<UnsavedWork> {
        // Bound, so that neither `core.worktree` nor a repository around the
        // folder answers for it.
        let env = Env::from([
            ("GIT_DIR".into(), worktree.join(".git").into_os_string()),
            ("GIT_WORK_TREE".into(), worktree.into()),
        ]);
        let status = Exec::new(
            OPERATION,
            worktree,
            [
                "status",
                "--porcelain",
                "--untracked-files=normal",
                "--ignore-submodules=none",
            ],
        )
        .env(&env)
        .max_output(STATUS_MAX_BYTES)
        .truncate()
        .timeout(TIMEOUT);
        let status = self.run_git(status).await?;
        let branch = ["symbolic-ref", "--quiet", "--short", "HEAD"];
        let branch = Exec::new(OPERATION, worktree, branch)
            .env(&env)
            .timeout(TIMEOUT)
            .allow_failure();
        let branch = self.run_git(branch).await?;
        let mut args = vec![
            "rev-list".to_owned(),
            "--count".to_owned(),
            "HEAD".to_owned(),
            "--not".to_owned(),
            "--remotes".to_owned(),
        ];
        if branch.exit_code == 0 {
            args.push(format!("--exclude={}", js_trim(&branch.stdout)));
        }
        args.push("--branches".to_owned());
        let commits = Exec::new(OPERATION, worktree, args)
            .env(&env)
            .timeout(TIMEOUT);
        let commits = self.stdout(commits).await?;
        Ok(UnsavedWork {
            uncommitted: !status.stdout.is_empty() || status.stdout_truncated,
            // Whatever this is, it is not "none".
            unpushed: js_trim(&commits).parse().unwrap_or(u64::MAX),
        })
    }
}
