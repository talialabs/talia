//! Worktrees for threads, as `createWorktree` in `GitVcsDriverCore.ts` makes
//! them: the folder name, the new branch and its tracking, sparse patterns,
//! submodules, and what is cleaned up when the checkout fails.
//!
//! Cancel with the driver's token, not by dropping the future: a dropped
//! future stops git but cannot remove what was half made.

mod base;
mod branches;
mod index_refresh;
mod inspect;
mod list;
mod recreate;
mod remote;
mod remove;
mod submodule_work;
mod submodules;
mod unsaved;

pub(crate) use remote::{fetch_failure_detail, is_ref_lock_failure, parse_remote_ref};

use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use regex::Regex;
use sha2::{Digest, Sha256};
use tokio_util::sync::CancellationToken;

use crate::checkout_cache::{CheckoutCache, Creation};
use crate::core::{Exec, Lines};
use crate::driver::{GitDriver, resolve_path, strip_newline};
use crate::error::{Error, GitCommandError, GitFailureReason, Result};
use crate::project_file::{SubmoduleMode, parse_project_file};
use crate::text::ascii_trim;
use talia_prims::js::trim as js_trim;

pub use base::WorktreeStart;
pub(crate) use index_refresh::{IndexRefreshes, Swapping, is_locked, swapping};
pub use inspect::{ShippedRef, WorktreeState};
pub use remote::{BaseCommit, RemoteBranch};
pub use remove::{
    Aside, RemoveWorktree, Removing, Unasked, drop_aside, empty_aside, is_aside, look_aside,
    put_back, written_since,
};
pub use submodule_work::{CountToo, SubmoduleWork};
pub use unsaved::UnsavedWork;

const PROJECT_FILE_NAME: &str = "t3.json";
/// Of the hash in a worktree's folder name.
const HASH_BYTES: usize = 8;
/// UTF-8 bytes of the branch kept in a folder name.
const FOLDER_PREFIX_MAX_BYTES: usize = 23;
const MACOS_CHECKOUT_WORKERS_CAP: usize = 6;
const CONFIG_LOCK_RETRIES: u32 = 10;
const CONFIG_LOCK_RETRY_SPACING: Duration = Duration::from_millis(50);

#[derive(Clone, Debug, Default)]
pub struct NewWorktree {
    pub cwd: PathBuf,
    /// What to check out, or what the new branch starts at.
    pub ref_name: String,
    pub new_ref_name: Option<String>,
    /// Recorded as the new branch's merge base.
    pub base_ref_name: Option<String>,
    /// Chosen by the caller; otherwise named under the worktrees folder.
    pub path: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub struct WorktreeSettings {
    /// The server's own worktrees folder, `<home>/worktrees` upstream.
    pub default_directory: PathBuf,
    /// The `worktreesDirectory` setting; empty means the default.
    pub directory: String,
    /// The user's home, for a setting that starts with `~`.
    pub home: PathBuf,
    /// The `worktreeSubmodules` setting, which overrides `t3.json`.
    pub submodules: Option<SubmoduleMode>,
    /// Wait out the checkout's second so the returned index is not racy.
    pub refresh_index_before_returning: bool,
    /// The `fastWorktreeCheckout` setting: the cache to clone from, where it
    /// is on and the platform can.
    pub checkout_cache: Option<CheckoutCache>,
}

/// What a caller can show while a worktree is made.
#[derive(Clone, Copy, Debug)]
pub enum WorktreeEvent<'a> {
    BranchCreated,
    Checkout {
        percent: u64,
        completed: u64,
        total: u64,
    },
    /// The folder exists and belongs to this creation.
    Claimed(&'a str),
    SubmodulesDisabled {
        by_project_file: bool,
    },
    SubmodulesStarted,
    SubmoduleLine(&'a str),
    SubmodulesFinished {
        ok: bool,
        detail: Option<&'a str>,
    },
}

pub type WorktreeProgress = Arc<dyn Fn(WorktreeEvent<'_>) + Send + Sync>;

/// Something to do in a new worktree once it is checked out, before its
/// submodules are filled and while no other creation can take its branch.
pub type InWorktree<'a> =
    Box<dyn FnOnce(PathBuf) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>> + Send + 'a>;

/// What the commands that make a branch are called in errors.
pub(crate) struct BranchOperations {
    pub create: &'static str,
    pub resolve: &'static str,
    pub track: &'static str,
    /// The detail when git gives no reason of its own.
    pub fallback: &'static str,
}

const NEW_BRANCH: BranchOperations = BranchOperations {
    create: "GitVcsDriver.createWorktree.createBranch",
    resolve: "GitVcsDriver.createWorktree.createBranch.resolveStartPoint",
    track: "GitVcsDriver.createWorktree.createBranch.track",
    fallback: "git branch failed",
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Worktree {
    pub path: String,
    pub ref_name: String,
}

struct BranchBase {
    base_ref: String,
    branch_name: String,
}

/// Which parts of a creation happened, for the cleanup.
#[derive(Default)]
struct Made {
    branch: bool,
    claimed: bool,
    /// Its removal was tried and failed, so what is left stays locked.
    stays_locked: bool,
}

pub(crate) fn refuse_option_like(operation: &'static str, cwd: &Path, name: &str) -> Result<()> {
    if name != "-" && name.starts_with('-') {
        return Err(GitCommandError::new(
            operation,
            "git",
            cwd,
            "Ref names cannot start with '-'.",
        )
        .into());
    }
    Ok(())
}

fn default_checkout_workers() -> String {
    if cfg!(target_os = "macos") {
        let cores = std::thread::available_parallelism().map_or(1, usize::from);
        cores.min(MACOS_CHECKOUT_WORKERS_CAP).to_string()
    } else {
        "0".to_owned()
    }
}

/// The folder new worktrees go into. `None` for a setting that is not an
/// absolute folder or is a root.
pub fn worktrees_directory(settings: &WorktreeSettings) -> Option<PathBuf> {
    let setting = settings.directory.as_str();
    if setting.is_empty() {
        return Some(settings.default_directory.clone());
    }
    let expanded = if setting == "~" {
        settings.home.clone()
    } else if let Some(rest) = setting.strip_prefix("~/").or(setting.strip_prefix("~\\")) {
        settings.home.join(rest.trim_start_matches('/'))
    } else {
        PathBuf::from(setting)
    };
    if !expanded.is_absolute() {
        return None;
    }
    let resolved = resolve_path(&expanded, "");
    resolved.parent().is_some().then_some(resolved)
}

/// Whether the server's home lies in a linked worktree. Its data is then a copy,
/// made for developing (`resolveWorktreeT3Home`), and names the real worktrees
/// and the threads of the repository that both share. Upstream looks only
/// beside the home.
#[must_use]
pub fn is_home_in_worktree(home: &Path) -> bool {
    let real = std::fs::canonicalize(home).unwrap_or_else(|_| home.to_owned());
    [home, &real]
        .iter()
        .flat_map(|home| home.ancestors().skip(1))
        .any(|around| around.join(".git").is_file())
}

/// Whether a folder has a name as [`default_worktree_path`] gives.
#[must_use]
pub fn is_own_worktree_name(name: &str) -> bool {
    name.rsplit_once('-').is_some_and(|(_, hash)| {
        let is_hex = |c: u8| c.is_ascii_digit() || (b'a'..=b'f').contains(&c);
        hash.len() == HASH_BYTES * 2 && hash.bytes().all(is_hex)
    })
}

/// `<folder>/<repository>/<branch prefix>-<hash of repository and branch>`.
fn default_worktree_path(parent: &Path, cwd: &Path, common: &str, branch: &str) -> PathBuf {
    let repository = resolve_path(cwd, "");
    let mut prefix = String::new();
    for c in branch.chars() {
        let c = if c == '/' { '-' } else { c };
        if prefix.len() + c.len_utf8() > FOLDER_PREFIX_MAX_BYTES {
            break;
        }
        prefix.push(c);
    }
    let digest = Sha256::digest(format!("{common}\0{branch}").as_bytes());
    let hash: String = digest
        .iter()
        .take(HASH_BYTES)
        .map(|b| format!("{b:02x}"))
        .collect();
    let mut path = parent.to_owned();
    if let Some(name) = repository.file_name() {
        path.push(name);
    }
    path.push(format!("{prefix}-{hash}"));
    path
}

static CHECKOUT_PROGRESS: LazyLock<Regex> = LazyLock::new(|| {
    #[allow(clippy::unwrap_used, reason = "the pattern is a constant")]
    Regex::new(r"Updating files:\s+([0-9]+)%\s+\(([0-9]+)/([0-9]+)\)").unwrap()
});

fn parse_checkout_progress(line: &str) -> Option<WorktreeEvent<'static>> {
    let found = CHECKOUT_PROGRESS.captures(line)?;
    let number = |i: usize| found.get(i)?.as_str().parse::<u64>().ok();
    Some(WorktreeEvent::Checkout {
        percent: number(1)?.min(100),
        completed: number(2)?,
        total: number(3)?,
    })
}

fn is_config_locked(error: &Error) -> bool {
    matches!(error, Error::Git(e) if e.reason == Some(GitFailureReason::ConfigLocked))
}

impl GitDriver {
    pub(crate) async fn stdout(&self, exec: Exec<'_>) -> Result<String> {
        Ok(self.run_git(exec).await?.stdout)
    }

    /// Runs a write that is safe to repeat, waiting out another git's lock on
    /// the shared config.
    pub(crate) async fn retry_config_locked<'a>(&self, make: impl Fn() -> Exec<'a>) -> Result<()> {
        let mut attempt = 0;
        loop {
            match self.run_git(make()).await {
                Err(error) if is_config_locked(&error) && attempt < CONFIG_LOCK_RETRIES => {
                    attempt += 1;
                    tokio::select! {
                        () = self.vcs.cancel.cancelled() => return Err(Error::Cancelled),
                        () = tokio::time::sleep(CONFIG_LOCK_RETRY_SPACING) => {}
                    }
                }
                result => return result.map(|_| ()),
            }
        }
    }

    pub(crate) async fn read_config(&self, cwd: &Path, key: &str) -> Result<Option<String>> {
        let exec = Exec::new(
            "GitVcsDriver.readConfigValue",
            cwd,
            ["config", "--get", key],
        )
        .allow_failure();
        let value = self.stdout(exec).await?;
        Ok(Some(ascii_trim(&value).to_owned()).filter(|v| !v.is_empty()))
    }

    pub(crate) async fn write_config(&self, cwd: &Path, key: &str, value: &str) -> Result<()> {
        self.retry_config_locked(|| {
            Exec::new("GitVcsDriver.writeConfigValue", cwd, ["config", key, value])
                .stable()
                .writes_shared_config()
        })
        .await
    }

    pub(crate) async fn show_ref(
        &self,
        operation: &'static str,
        cwd: &Path,
        full_name: &str,
    ) -> Result<bool> {
        let exec = Exec::new(
            operation,
            cwd,
            ["show-ref", "--verify", "--quiet", full_name],
        )
        .allow_failure()
        .timeout(Duration::from_secs(5));
        Ok(self.run_git(exec).await?.exit_code == 0)
    }

    pub(crate) async fn branch_exists(&self, cwd: &Path, name: &str) -> Result<bool> {
        let full = format!("refs/heads/{name}");
        self.show_ref("GitVcsDriver.branchExists", cwd, &full).await
    }

    /// Git refuses a name that a branch and a tag share.
    async fn qualify_branch(&self, cwd: &Path, name: &str) -> Result<String> {
        if !name.starts_with("refs/") && self.branch_exists(cwd, name).await? {
            Ok(format!("refs/heads/{name}"))
        } else {
            Ok(name.to_owned())
        }
    }

    /// `git branch`, then tracking for a remote start point with a write that
    /// can retry.
    pub(crate) async fn create_branch_at(
        &self,
        operations: &BranchOperations,
        cwd: &Path,
        branch: &str,
        start: &str,
    ) -> Result<()> {
        let start = if start == "-" {
            "@{-1}".to_owned()
        } else {
            self.qualify_branch(cwd, start).await?
        };
        let note = self.note_of_start(cwd, &start).await?;
        let exec = Exec::new(
            operations.create,
            cwd,
            ["branch", "--no-track", "--", branch, &start],
        )
        .stable()
        .fallback(operations.fallback);
        self.run_git(exec).await?;
        if let Some(note) = note {
            self.keep_note(cwd, branch, &note).await?;
        }
        Ok(())
    }

    pub(crate) async fn track_start_point(
        &self,
        operations: &BranchOperations,
        cwd: &Path,
        branch: &str,
        start: &str,
    ) -> Result<()> {
        let start = if start == "-" {
            "@{-1}".to_owned()
        } else {
            self.qualify_branch(cwd, start).await?
        };
        let exec = Exec::new(
            operations.resolve,
            cwd,
            ["rev-parse", "--symbolic-full-name", &start],
        )
        .allow_failure();
        let ran = self.run_git(exec).await?;
        if ran.exit_code != 0 {
            return Ok(());
        }
        let start_ref = ascii_trim(&ran.stdout);
        if !start_ref.starts_with("refs/remotes/") {
            return Ok(());
        }
        let upstream = format!("--set-upstream-to={start_ref}");
        let written = self
            .retry_config_locked(|| {
                Exec::new(operations.track, cwd, ["branch", &upstream, "--", branch])
                    .stable()
                    .writes_shared_config()
            })
            .await;
        match written {
            Err(error) if error.is_cancelled() => Err(error),
            Err(error) => {
                tracing::warn!(%error, "created the branch without tracking its start point");
                Ok(())
            }
            Ok(()) => Ok(()),
        }
    }

    /// The branch `name` names, local or on a remote.
    async fn resolve_branch_base(&self, cwd: &Path, name: &str) -> Result<Option<BranchBase>> {
        let qualified = self.qualify_branch(cwd, name).await?;
        let exec = Exec::new(
            "GitVcsDriver.resolveBranchName.resolveRef",
            cwd,
            [
                "rev-parse",
                "--symbolic-full-name",
                "--verify",
                "--end-of-options",
                &qualified,
            ],
        )
        .stable()
        .allow_failure();
        let ran = self.run_git(exec).await?;
        if ran.exit_code != 0 {
            if crate::core::is_non_repository(&ran.stderr)
                || name == "HEAD"
                || name == "@"
                || name.starts_with("refs/")
            {
                return Ok(None);
            }
            let remote = match self.primary_remote(cwd).await {
                Err(error) if error.is_cancelled() => return Err(error),
                remote => remote.ok().flatten(),
            };
            let Some(remote) = remote else {
                return Ok(None);
            };
            let full = format!("refs/remotes/{remote}/{name}");
            let exists = Exec::new(
                "GitVcsDriver.remoteBranchExists",
                cwd,
                ["show-ref", "--verify", "--quiet", &full],
            )
            .allow_failure();
            return Ok(
                (self.run_git(exists).await?.exit_code == 0).then(|| BranchBase {
                    base_ref: full,
                    branch_name: name.to_owned(),
                }),
            );
        }
        let full = ascii_trim(&ran.stdout);
        if let Some(branch) = full.strip_prefix("refs/heads/") {
            return Ok(Some(BranchBase {
                base_ref: full.to_owned(),
                branch_name: branch.to_owned(),
            }));
        }
        let Some(short) = full.strip_prefix("refs/remotes/") else {
            return Ok(None);
        };
        let remotes = self.remotes_longest_first(cwd).await?;
        Ok(
            remote::parse_remote_ref(short, &remotes).map(|parsed| BranchBase {
                base_ref: full.to_owned(),
                branch_name: parsed.branch,
            }),
        )
    }

    /// The sparse-checkout patterns `t3.json` of `name` points at.
    async fn read_sparse_patterns(&self, cwd: &Path, name: &str) -> Result<Option<String>> {
        let reference = if name == "-" { "@{-1}" } else { name };
        let object = format!("{reference}:{PROJECT_FILE_NAME}");
        let exec = Exec::new(
            "GitVcsDriver.createWorktree.readProjectFile",
            cwd,
            ["show", &object],
        )
        .allow_failure();
        let ran = self.run_git(exec).await?;
        if ran.exit_code != 0 {
            return Ok(None);
        }
        let Some(file) = parse_project_file(&ran.stdout) else {
            tracing::warn!("t3.json is invalid; checking out the full worktree");
            return Ok(None);
        };
        let Some(named) = file.sparse_patterns_path else {
            return Ok(None);
        };
        // `<ref>:./path` would be read from the working directory.
        let mut path = named.as_str();
        while let Some(rest) = path.strip_prefix("./") {
            path = rest.trim_start_matches('/');
        }
        if !path.split('/').any(|segment| segment == "..") {
            let object = format!("{reference}:{path}");
            let exec = Exec::new(
                "GitVcsDriver.createWorktree.readSparsePatterns",
                cwd,
                ["cat-file", "blob", &object],
            )
            .allow_failure();
            let patterns = self.run_git(exec).await?;
            if patterns.exit_code == 0 {
                return Ok(Some(patterns.stdout));
            }
        }
        Err(GitCommandError::new(
            "GitVcsDriver.createWorktree",
            "git worktree add",
            cwd,
            format!(
                "t3.json names the sparse-checkout pattern file \"{named}\", which is not a file in {name}."
            ),
        )
        .into())
    }

    /// A subfolder that git does not track only sits inside the repository.
    async fn require_tracked_folder(&self, cwd: &Path) -> Result<()> {
        let exec = Exec::new(
            "GitVcsDriver.createWorktree.checkRoot",
            cwd,
            ["rev-parse", "--show-prefix"],
        );
        if js_trim(&self.stdout(exec).await?).is_empty() {
            return Ok(());
        }
        let exec = Exec::new(
            "GitVcsDriver.createWorktree.checkTracked",
            cwd,
            ["rev-parse", "--verify", "--quiet", "HEAD:./"],
        )
        .allow_failure();
        if self.run_git(exec).await?.exit_code == 0 {
            return Ok(());
        }
        let exec = Exec::new(
            "GitVcsDriver.resolveRepositoryPaths.worktreeRoot",
            cwd,
            ["rev-parse", "--show-toplevel"],
        )
        .allow_failure();
        let ran = self.run_git(exec).await?;
        let root = if ran.exit_code == 0 {
            strip_newline(&ran.stdout)
        } else {
            "an ancestor folder"
        };
        Err(GitCommandError::new(
            "GitVcsDriver.createWorktree",
            "git worktree add",
            cwd,
            format!(
                "Cannot create a worktree from \"{}\" because it is not tracked by the Git repository at \"{root}\" that contains it. Add the repository root as a project to create a worktree of that repository, or run git init in the project folder to give it its own repository.",
                cwd.display()
            ),
        )
        .into())
    }

    /// Checks out `request` into a new worktree.
    pub async fn create_worktree(
        &self,
        request: &NewWorktree,
        settings: &WorktreeSettings,
        progress: Option<&WorktreeProgress>,
    ) -> Result<Worktree> {
        self.create_worktree_and(request, settings, progress, None)
            .await
    }

    /// The same, with something to do in it as soon as it is there.
    pub async fn create_worktree_and(
        &self,
        request: &NewWorktree,
        settings: &WorktreeSettings,
        progress: Option<&WorktreeProgress>,
        then: Option<InWorktree<'_>>,
    ) -> Result<Worktree> {
        let done = self
            .create_worktree_inner(request, settings, progress, then)
            .await;
        self.invalidate_refs(request.cwd.as_path()).await;
        done
    }

    async fn create_worktree_inner(
        &self,
        request: &NewWorktree,
        settings: &WorktreeSettings,
        progress: Option<&WorktreeProgress>,
        then: Option<InWorktree<'_>>,
    ) -> Result<Worktree> {
        const OPERATION: &str = "GitVcsDriver.createWorktree";
        let cwd = request.cwd.as_path();
        refuse_option_like(OPERATION, cwd, &request.ref_name)?;
        let new_branch = request.new_ref_name.as_deref().filter(|n| !n.is_empty());
        if let Some(name) = new_branch {
            refuse_option_like(OPERATION, cwd, name)?;
        }
        self.require_tracked_folder(cwd).await?;
        let target = new_branch.unwrap_or(&request.ref_name);
        let common = self
            .common_dir(cwd)
            .await?
            .map_or_else(|| "null".to_owned(), |p| p.to_string_lossy().into_owned());

        let raw_path = match &request.path {
            Some(path) => PathBuf::from(path),
            None => {
                let Some(parent) = worktrees_directory(settings) else {
                    return Err(GitCommandError::new(
                        OPERATION,
                        "git worktree add",
                        cwd,
                        format!(
                            "The worktree location \"{}\" must be an absolute folder on this machine, not a drive root. Change it in Settings → Worktrees.",
                            settings.directory
                        ),
                    )
                    .into());
                };
                default_worktree_path(&parent, cwd, &common, target)
            }
        };
        // Read before the branch exists, so a missing pattern file leaves nothing.
        let sparse = self.read_sparse_patterns(cwd, &request.ref_name).await?;
        // Upstream locks only what comes with a new branch. A sparse checkout has
        // neither an index nor a lock of git's between `worktree add` and
        // `checkout`: without ours, a server killed there leaves what reads as a
        // person's own `--no-checkout` worktree.
        let lock_reason = match new_branch.is_some() || sparse.is_some() {
            true => {
                let exec = Exec::new(
                    "GitVcsDriver.createWorktree.capabilities",
                    cwd,
                    ["worktree", "add", "-h"],
                )
                .allow_failure();
                let help = self.run_git(exec).await?;
                (help.stdout.contains("--reason") || help.stderr.contains("--reason"))
                    .then(|| format!("t3-create-{}", self.ids.v4()))
            }
            false => None,
        };
        let workers = self
            .read_config(cwd, "checkout.workers")
            .await?
            .unwrap_or_else(default_checkout_workers);
        let base = match (new_branch, request.base_ref_name.as_deref()) {
            (Some(_), Some(base)) if !base.is_empty() => {
                self.resolve_branch_base(cwd, base).await?
            }
            _ => None,
        };

        let key = format!("{common}\0{target}");
        let guard = self.creation_locks.lock(key.as_ref()).await;
        let mut made = Made::default();
        let checkout = Checkout {
            request,
            new_branch,
            raw_path,
            sparse,
            lock_reason: lock_reason.as_deref(),
            workers,
            progress,
            cache: settings.checkout_cache.as_ref(),
        };
        let result = self.check_out(checkout, &mut made).await;
        if let (Ok(path), Some(then)) = (&result, then) {
            then(path.clone()).await;
        }
        // Cleanup runs even when the creation was cancelled.
        let cleanup = self.with_cancel(CancellationToken::new());
        if let (Err(error), Some(branch)) = (&result, new_branch)
            && made.branch
            && !made.claimed
        {
            // A failed hook keeps its worktree, as git does; a cancel drops it.
            let released = match &lock_reason {
                Some(reason) if error.is_cancelled() => {
                    cleanup.release_registration(cwd, reason, true).await
                }
                _ => Ok(()),
            };
            made.stays_locked |= released.is_err();
            let deleted = match released {
                Ok(()) => cleanup.delete_local_branch(cwd, branch, true).await,
                failed => failed,
            };
            if let Err(error) = deleted {
                tracing::warn!(%error, "could not clean up a failed worktree or its branch");
            }
        }
        if let Some(reason) = &lock_reason
            && !made.stays_locked
            && let Err(error) = cleanup.release_registration(cwd, reason, false).await
        {
            tracing::warn!(%error, "could not unlock a created worktree");
        }
        drop(guard);
        let worktree = result?;

        self.update_submodules(&worktree, settings, progress)
            .await?;
        match self
            .refresh_new_index(&worktree, settings.refresh_index_before_returning)
            .await
        {
            Err(error) if error.is_cancelled() => return Err(error),
            Err(error) => tracing::warn!(%error, "worktree index refresh failed"),
            Ok(()) => {}
        }

        if let (Some(branch), Some(base)) = (new_branch, base) {
            let written = async {
                let key = format!("branch.{branch}.t3-merge-base");
                self.write_config(cwd, &key, &base.branch_name).await?;
                if base.base_ref.starts_with("refs/remotes/") {
                    let key = format!("branch.{branch}.t3-merge-base-ref");
                    self.write_config(cwd, &key, &base.base_ref).await?;
                }
                Ok::<_, Error>(())
            };
            match written.await {
                Err(error) if error.is_cancelled() => return Err(error),
                Err(error) => {
                    tracing::warn!(%error, "worktree base-ref configuration failed");
                }
                Ok(()) => {}
            }
        }
        Ok(Worktree {
            path: worktree.to_string_lossy().into_owned(),
            ref_name: target.to_owned(),
        })
    }

    /// Returns once no worktree of `branch` of the repository at `cwd` is being
    /// made through this driver or a clone of it.
    pub async fn creation_over(&self, cwd: &Path, branch: &str) {
        let Ok(common) = self.common_dir(cwd).await else {
            return;
        };
        let common = common.map_or_else(|| "null".to_owned(), |p| p.to_string_lossy().into_owned());
        let key = format!("{common}\0{branch}");
        drop(self.creation_locks.lock(key.as_ref()).await);
    }

    /// The part held under the creation lock: the branch and the checkout.
    async fn check_out(&self, checkout: Checkout<'_>, made: &mut Made) -> Result<PathBuf> {
        let Checkout {
            request,
            new_branch,
            raw_path,
            sparse,
            lock_reason,
            workers,
            progress,
            cache,
        } = checkout;
        let cwd = request.cwd.as_path();
        if let Some(branch) = new_branch {
            if self.cancel().is_cancelled() {
                return Err(Error::Cancelled);
            }
            // A cancel does not end `git branch`: the branch could be there
            // without this call knowing it for its own, which the cleanup
            // must (upstream: uninterruptible).
            self.with_cancel(CancellationToken::new())
                .create_branch_at(&NEW_BRANCH, cwd, branch, &request.ref_name)
                .await?;
            made.branch = true;
            if let Some(progress) = progress {
                progress(WorktreeEvent::BranchCreated);
            }
            if self.cancel().is_cancelled() {
                return Err(Error::Cancelled);
            }
            self.track_start_point(&NEW_BRANCH, cwd, branch, &request.ref_name)
                .await?;
        }
        // Later steps run inside the worktree, so resolve as `worktree add` does.
        let mut path = resolve_path(cwd, &raw_path.to_string_lossy());
        if request.path.is_none() {
            // The name is stable per branch; an earlier folder must not block it.
            let base = path.clone().into_os_string();
            let mut suffix = 2;
            while tokio::fs::try_exists(&path).await.unwrap_or(false) {
                let mut next = base.clone();
                next.push(format!("-{suffix}"));
                path = next.into();
                suffix += 1;
            }
        }
        let checkout_ref = new_branch.unwrap_or(&request.ref_name);
        // The cache clones a full checkout, so a sparse worktree uses git's.
        let cache = cache.filter(|_| sparse.is_none());
        let generation = cache.map(CheckoutCache::generation);
        let cloned = match cache {
            Some(cache) => {
                let creation = Creation {
                    cwd,
                    worktree: &path,
                    ref_name: checkout_ref,
                    workers: &workers,
                    lock_reason,
                };
                cache.create(self, creation).await?
            }
            None => false,
        };
        let cache_workers = workers.clone();
        let workers = format!("checkout.workers={workers}");

        let mut args: Vec<std::ffi::OsString> =
            ["-c", &workers, "worktree", "add"].map(Into::into).into();
        if sparse.is_some() {
            args.push("--no-checkout".into());
        }
        if let Some(reason) = lock_reason {
            args.extend(["--lock", "--reason", reason].map(Into::into));
        }
        args.push("--".into());
        args.push(path.clone().into_os_string());
        args.push(checkout_ref.into());
        let watch = progress.filter(|_| sparse.is_none());
        if !cloned {
            self.run_checkout(
                "GitVcsDriver.createWorktree",
                cwd,
                args,
                "git worktree add failed",
                watch,
            )
            .await?;
        }

        if let Some(patterns) = &sparse {
            let filled = async {
                // The first sparse checkout enables `extensions.worktreeConfig`.
                let exec = Exec::new(
                    "GitVcsDriver.createWorktree.sparseCheckout",
                    &path,
                    ["sparse-checkout", "set", "--no-cone", "--stdin"],
                )
                .stdin(patterns.as_bytes())
                .writes_shared_config();
                self.run_git(exec).await?;
                self.run_checkout(
                    "GitVcsDriver.createWorktree.checkout",
                    &path,
                    ["-c", &workers, "checkout"].map(Into::into).into(),
                    "git checkout failed",
                    progress,
                )
                .await
            }
            .await;
            if let Err(error) = filled {
                // A worktree without its files is no use.
                let cleanup = self.with_cancel(CancellationToken::new());
                let removed = match lock_reason {
                    Some(reason) => cleanup.release_registration(cwd, reason, true).await,
                    None => {
                        let remove = RemoveWorktree {
                            cwd: cwd.to_owned(),
                            path: path.clone(),
                            force: true,
                            allow_untracked: false,
                        };
                        cleanup.remove_worktree(&remove).await
                    }
                };
                if let Err(failed) = removed {
                    made.stays_locked = true;
                    tracing::warn!(error = %failed, "could not remove an empty worktree");
                }
                return Err(error);
            }
        }
        if let (Some(cache), Some(generation)) = (cache, generation) {
            cache.schedule(self, &path, generation, &cache_workers);
        }
        if let Some(progress) = progress {
            progress(WorktreeEvent::Claimed(&path.to_string_lossy()));
            made.claimed = true;
        }
        Ok(path)
    }

    /// A checkout with no time limit, since hooks can run for minutes.
    async fn run_checkout(
        &self,
        operation: &'static str,
        cwd: &Path,
        args: Vec<std::ffi::OsString>,
        fallback: &str,
        progress: Option<&WorktreeProgress>,
    ) -> Result<()> {
        let mut lines = progress.map(|progress| {
            Lines::new(move |line: &str| {
                if let Some(event) = parse_checkout_progress(line) {
                    progress(event);
                }
            })
        });
        let mut sink = lines.as_mut().map(|lines| |chunk: &[u8]| lines.push(chunk));
        let mut exec = Exec::new(operation, cwd, args)
            .stable()
            .fallback(fallback)
            .no_timeout()
            .truncate();
        if let Some(sink) = sink.as_mut() {
            // Git prints progress to a pipe only once this delay has passed.
            exec = exec.var("GIT_PROGRESS_DELAY", "0");
            exec.on_stderr = Some(sink);
        }
        let result = self.run_git(exec).await;
        if let Some(lines) = lines.as_mut() {
            lines.finish();
        }
        result.map(|_| ())
    }
}

/// What the locked part of a creation works from.
struct Checkout<'a> {
    request: &'a NewWorktree,
    new_branch: Option<&'a str>,
    raw_path: PathBuf,
    sparse: Option<String>,
    lock_reason: Option<&'a str>,
    workers: String,
    progress: Option<&'a WorktreeProgress>,
    cache: Option<&'a CheckoutCache>,
}
