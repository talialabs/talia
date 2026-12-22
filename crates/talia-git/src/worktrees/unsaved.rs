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
    /// not count. A new folder counts once, and more than fit in 64 KiB of
    /// names are not counted.
    pub uncommitted: usize,
    /// Commits of a detached `HEAD` that no branch, remote branch or tag has.
    /// Those of a branch are not lost: it stays when its worktree goes.
    pub unreachable: u64,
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
        // Fails if the branch has no ref any more: then nothing holds its commits.
        let args = [
            "rev-list",
            "--count",
            "HEAD",
            "--not",
            "--branches",
            "--remotes",
            "--tags",
        ];
        let commits = Exec::new(OPERATION, worktree, args)
            .env(&env)
            .timeout(TIMEOUT);
        let commits = self.stdout(commits).await?;
        Ok(UnsavedWork {
            uncommitted: status.stdout.lines().count(),
            // Whatever this is, it is not "none".
            unreachable: js_trim(&commits).parse().unwrap_or(u64::MAX),
        })
    }
}
