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

/// A file system monitor that lags or fails would hide changes.
pub(super) const NO_MONITOR: [&str; 2] = ["-c", "core.fsmonitor=false"];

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
    /// A git command writes the index, or was ended while it did.
    IndexLocked,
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

/// A name that is no UTF-8 does not come out of git's output as it is on disk,
/// so whether it is there cannot be looked up.
fn is_misread(name: &str) -> bool {
    name.contains('\u{FFFD}')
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
        if is_misread(submodule) || holds_something(&folder).await {
            return Some(UnsavedWork::InSubmodule(submodule.to_owned()));
        }
    }
    None
}

impl GitDriver {
    /// `worktree` is the top of a worktree. An error means that it is not known.
    /// Repositories in ignored folders are not looked for: git cannot tell.
    pub async fn unsaved_work(&self, worktree: &Path) -> Result<Option<UnsavedWork>> {
        self.unsaved_work_beside(worktree, &[]).await
    }

    /// Whether a merge, a rebase or the like is not finished in the checkout
    /// of `cwd`.
    pub async fn half_done(&self, cwd: &Path) -> Result<bool> {
        let args = ["rev-parse", "--absolute-git-dir"];
        let admin = self
            .stdout(Exec::new(OPERATION, cwd, args).stable())
            .await?;
        let admin = resolve_path(cwd, strip_newline(&admin));
        for file in HALF_DONE {
            if present(admin.join(file)).await {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// [`Self::unsaved_work`] without what is at `nested`, paths below
    /// `worktree` of checkouts that the caller asks about themselves.
    pub async fn unsaved_work_beside(
        &self,
        worktree: &Path,
        nested: &[String],
    ) -> Result<Option<UnsavedWork>> {
        let is_nested = |path: &str| nested.iter().any(|it| it == path.trim_end_matches('/'));
        // Bound, so that neither `core.worktree` nor a repository around the
        // folder answers for it.
        let env = Env::from([
            ("GIT_DIR".into(), worktree.join(".git").into_os_string()),
            ("GIT_WORK_TREE".into(), worktree.into()),
        ]);
        let git = async |args: &[&str]| {
            let args = NO_MONITOR.iter().chain(args);
            let exec = Exec::new(OPERATION, worktree, args)
                .env(&env)
                .stable()
                .max_output(LIST_MAX_BYTES)
                .timeout(TIMEOUT);
            self.stdout(exec).await
        };
        let admin = git(&["rev-parse", "--absolute-git-dir"]).await?;
        let admin = resolve_path(worktree, strip_newline(&admin));
        if present(admin.join("index.lock")).await {
            return Ok(Some(UnsavedWork::IndexLocked));
        }
        for file in HALF_DONE {
            if present(admin.join(file)).await {
                return Ok(Some(UnsavedWork::HalfDone));
            }
        }

        let status = Exec::new(
            OPERATION,
            worktree,
            NO_MONITOR.iter().chain(&[
                "status",
                "--porcelain",
                "-z",
                // A folder of nothing but nested checkouts counts for nothing.
                if nested.is_empty() {
                    "--untracked-files=normal"
                } else {
                    "--untracked-files=all"
                },
                "--ignore-submodules=none",
            ]),
        )
        .env(&env)
        .max_output(STATUS_MAX_BYTES)
        .truncate()
        .timeout(TIMEOUT);
        let status = self.run_git(status).await?.stdout;
        let mut entries = status.split_terminator('\0');
        let mut files = 0;
        while let Some(entry) = entries.next() {
            let (Some(state), Some(path)) = (entry.get(..2), entry.get(3..)) else {
                files += 1;
                continue;
            };
            // A rename or copy is followed by the name it had.
            if state.contains(['R', 'C']) {
                entries.next();
            }
            // What is staged of a nested checkout is this worktree's own.
            if !is_nested(path) || !state.starts_with([' ', '?']) {
                files += 1;
            }
        }
        // More than was read is more than the nested ones.
        if files == 0 && status.len() >= STATUS_MAX_BYTES {
            files = 1;
        }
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
            if unchecked && (is_misread(file) || found().await.is_ok()) {
                return Ok(Some(UnsavedWork::Unchecked(file.to_owned())));
            }
        }
        let staged = git(&["ls-files", "--stage", "-z"]).await?;
        let own: Vec<&str> = staged
            .split('\0')
            .filter(|entry| {
                !entry
                    .split_once('\t')
                    .is_some_and(|(_, path)| is_nested(path))
            })
            .collect();
        Ok(submodule_work(worktree, &admin, &own.join("\0")).await)
    }
}
