//! What would be lost with a worktree. Upstream has no such check for a
//! removal that a person asked for; talia does not remove what is only there.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::core::Exec;
use crate::driver::{GitDriver, resolve_path, strip_newline};
use crate::error::Result;
use crate::process::Env;
use talia_prims::js::trim as js_trim;

const OPERATION: &str = "GitDriver.unsavedWork";
const TIMEOUT: Duration = Duration::from_secs(60);
const STATUS_MAX_BYTES: usize = 64 * 1024;
pub(super) const LIST_MAX_BYTES: usize = 64 * 1024 * 1024;

/// In a worktree's git folder while something is only half done there. It can
/// hold work that is nowhere else, such as what `rebase --autostash` put away.
const HALF_DONE: [&str; 7] = [
    "rebase-merge",
    "rebase-apply",
    "MERGE_HEAD",
    "MERGE_AUTOSTASH",
    "CHERRY_PICK_HEAD",
    "REVERT_HEAD",
    "BISECT_LOG",
];

/// What is in a worktree and nowhere else, as far as git knows it. Ignored
/// files do not count.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UnsavedWork {
    /// A merge, a rebase or the like is not finished.
    HalfDone,
    /// Changed, staged or new files, those in submodules too. A new folder
    /// counts once, and more than fit in 64 KiB of names are not counted.
    /// `unreachable` is as in `Commits`, and may be none.
    Changes { files: usize, unreachable: u64 },
    /// Commits of a detached `HEAD` that no branch, remote branch or tag has.
    /// Those of a branch are not lost: it stays when its worktree goes.
    Commits(u64),
    /// This tracked file is there, and `git status` was told not to look at it.
    Unchecked(String),
    /// A submodule was checked out, so it may have commits of its own.
    Submodule,
    /// This submodule is not checked out, but its folder has files, of which
    /// `git status` says nothing.
    InSubmodule(String),
}

pub(super) async fn present(path: PathBuf) -> bool {
    tokio::fs::try_exists(path).await.unwrap_or(true)
}

/// Whether anything is in the folder. One that cannot be read may hold something.
async fn holds_something(folder: &Path) -> bool {
    match tokio::fs::read_dir(folder).await {
        Ok(mut entries) => !matches!(entries.next_entry().await, Ok(None)),
        Err(error) => error.kind() != ErrorKind::NotFound,
    }
}

/// What a submodule has in the worktree. `staged` is `ls-files --stage -z`.
pub(super) async fn submodule_work(
    worktree: &Path,
    admin: &Path,
    staged: &str,
) -> Option<UnsavedWork> {
    if present(admin.join("modules")).await {
        return Some(UnsavedWork::Submodule);
    }
    let links = staged
        .split('\0')
        .filter(|entry| entry.starts_with("160000 "));
    for (_, submodule) in links.filter_map(|entry| entry.split_once('\t')) {
        let folder = worktree.join(submodule);
        if present(folder.join(".git")).await {
            return Some(UnsavedWork::Submodule);
        }
        if holds_something(&folder).await {
            return Some(UnsavedWork::InSubmodule(submodule.to_owned()));
        }
    }
    None
}

impl GitDriver {
    /// `worktree` is the top of a worktree. An error means that it is not known.
    /// Repositories in ignored folders are not looked for: git cannot tell.
    pub async fn unsaved_work(&self, worktree: &Path) -> Result<Option<UnsavedWork>> {
        // Bound, so that neither `core.worktree` nor a repository around the
        // folder answers for it.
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
        for file in HALF_DONE {
            if present(admin.join(file)).await {
                return Ok(Some(UnsavedWork::HalfDone));
            }
        }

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
        let files = self.run_git(status).await?.stdout.lines().count();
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
        // Whatever else it says, it is not "none".
        let unreachable = js_trim(&git(&args).await?).parse().unwrap_or(u64::MAX);
        if files > 0 {
            return Ok(Some(UnsavedWork::Changes { files, unreachable }));
        }
        if unreachable > 0 {
            return Ok(Some(UnsavedWork::Commits(unreachable)));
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
                return Ok(Some(UnsavedWork::Unchecked(file.to_owned())));
            }
        }
        let staged = git(&["ls-files", "--stage", "-z"]).await?;
        Ok(submodule_work(worktree, &admin, &staged).await)
    }
}
