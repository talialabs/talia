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
pub(super) const HALF_DONE: [&str; 8] = [
    "rebase-merge",
    "rebase-apply",
    // The rest of several picks, when a conflict was resolved by `git commit`.
    "sequencer",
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
    /// Such commits that `HEAD` has left since: only its own log names them.
    LeftBehind(u64),
    /// This tracked file is there, and `git status` was told not to look at it.
    Unchecked(String),
    /// A submodule was checked out, so it may have commits of its own:
    /// [`GitDriver::submodules`] looks.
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
pub(super) fn is_misread(name: &str) -> bool {
    name.contains('\u{FFFD}')
}

/// Whether anything is in the folder. One that cannot be read may hold something.
pub(super) async fn holds_something(folder: &Path) -> bool {
    match tokio::fs::read_dir(folder).await {
        Ok(mut entries) => !matches!(entries.next_entry().await, Ok(None)),
        Err(error) => error.kind() != ErrorKind::NotFound,
    }
}

/// The paths of the submodules in `ls-files --stage -z`.
pub(super) fn gitlinks(staged: &str) -> impl Iterator<Item = &str> {
    staged
        .split('\0')
        .filter(|entry| entry.starts_with("160000 "))
        .filter_map(|entry| Some(entry.split_once('\t')?.1))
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
    for submodule in gitlinks(staged) {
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
    /// How many commits were made in the worktree that only its own log of
    /// `HEAD` still names, which goes with it. What a rebase made and dropped,
    /// or an amend on the branch, is none: the branch has a log of its own.
    async fn commits_left_behind(&self, worktree: &Path, env: &Env) -> Result<u64> {
        let git = |args: Vec<&str>| {
            Exec::new(OPERATION, worktree, args)
                .env(env)
                .stable()
                .max_output(LIST_MAX_BYTES)
                .timeout(TIMEOUT)
        };
        let log = ["-c", "log.showSignature=false", "reflog", "show"];
        let show = async |format: &str, of: &str| {
            let args = log.iter().copied().chain([format, of, "--"]);
            self.stdout(git(args.collect::<Vec<_>>())).await
        };
        let moves = show("--format=%H %gs", "HEAD").await?;
        let made = moves.lines().filter_map(|line| {
            let (commit, message) = line.split_once(' ')?;
            message.starts_with("commit").then(|| format!("{commit}\n"))
        });
        let mut wanted: String = made.collect();
        if wanted.is_empty() {
            return Ok(0);
        }
        let branch = git(vec!["symbolic-ref", "--quiet", "HEAD"]).allow_failure();
        let branch = self.run_git(branch).await?;
        if branch.exit_code == 0 {
            let had = show("--format=%H", strip_newline(&branch.stdout)).await?;
            wanted.extend(had.lines().map(|commit| format!("^{commit}\n")));
        }
        let args = vec![
            "rev-list",
            "--count",
            "--stdin",
            "--not",
            // Snapshots go with their thread, the others with the worktree.
            "--exclude=refs/t3/*",
            "--exclude=refs/bisect/*",
            "--exclude=refs/worktree/*",
            "--exclude=refs/rewritten/*",
            "--all",
        ];
        let count = self.stdout(git(args).stdin(wanted.as_bytes())).await?;
        // Whatever else it says, it is not "none".
        Ok(js_trim(&count).parse().unwrap_or(u64::MAX))
    }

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
        self.unsaved_work_of(worktree, nested, true).await
    }

    /// [`Self::unsaved_work_beside`]; without `commits` no commit counts, for a
    /// submodule whose commits the caller asks about itself.
    pub(super) async fn unsaved_work_of(
        &self,
        worktree: &Path,
        nested: &[String],
        commits: bool,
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
        let lock = admin.join("index.lock");
        if super::is_locked(&lock).await.unwrap_or(true) {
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
        let unreachable = match commits {
            true => js_trim(&git(&args).await?).parse().unwrap_or(u64::MAX),
            false => 0,
        };
        if files > 0 {
            return Ok(Some(UnsavedWork::Changes { files, unreachable }));
        }
        if unreachable > 0 {
            return Ok(Some(UnsavedWork::Commits(unreachable)));
        }
        if commits && let left_behind @ 1.. = self.commits_left_behind(worktree, &env).await? {
            return Ok(Some(UnsavedWork::LeftBehind(left_behind)));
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
