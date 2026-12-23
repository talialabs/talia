//! What the git panel shows of a work tree, as `statusDetailsLocal` in
//! `GitVcsDriverCore.ts` reads it.

mod branch;
mod fetch;
mod index;
pub(crate) mod parse;
mod poll;
pub mod refresh;
mod remote;
mod repack;
mod scan;

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Serialize;
use talia_contracts_rpc::{
    VcsStatusLocalResultBranchChanges, VcsStatusLocalResultWorkingTree,
    VcsStatusLocalResultWorkingTreeFilesItem,
};

use crate::cache::Ttl;
use crate::core::{Exec, is_non_repository};
use crate::driver::{GitDriver, resolve_path, strip_newline};
use crate::error::{Error, GitCommandError, Result};
use crate::vcs::WORKSPACE_HARDENED_CONFIG;

pub(crate) use parse::{is_unborn_head, parse_numstat_records};
pub use poll::StatusPoll;
pub use remote::{RemoteStatusDetails, RemoteStatusOptions};

/// Upstream's limit for the listings the panel reads.
pub(crate) const METADATA_MAX_OUTPUT_BYTES: usize = 16 * 1024 * 1024;
/// A read this slow after a skipped index refresh makes the next one refresh.
const INDEX_REFRESH_SLOW_READ: Duration = Duration::from_millis(200);
const STATIC_CACHE_TTL: Duration = Duration::from_secs(5 * 60);

/// What one driver remembers between status reads.
#[derive(Debug, Default)]
pub(crate) struct StatusState {
    has_remote: Ttl<PathBuf, bool>,
    default_branch: Ttl<PathBuf, Option<String>>,
    index: index::Refreshed,
    gitlinks: scan::Gitlinks,
    repacks: repack::Repacks,
    failures: branch::Failures,
    pub(crate) fetches: fetch::Fetches,
}

impl StatusState {
    pub(crate) fn forget_default_branch(&self, common_dir: &Path) {
        self.default_branch.remove(&common_dir.to_owned());
    }
}

#[derive(Clone, Copy, Debug)]
pub struct LocalStatusOptions {
    /// Ahead and behind counts, which may walk a lot of history.
    pub include_divergence: bool,
    pub include_numstat: bool,
    /// Totals against the base branch, as the panel's header shows.
    pub include_branch_changes: bool,
}

impl Default for LocalStatusOptions {
    fn default() -> Self {
        Self {
            include_divergence: true,
            include_numstat: true,
            include_branch_changes: false,
        }
    }
}

/// Upstream `GitStatusDetails`.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StatusDetails {
    pub is_repo: bool,
    pub has_origin_remote: bool,
    pub is_default_branch: bool,
    pub branch: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub head_sha: Option<String>,
    pub upstream_ref: Option<String>,
    pub has_working_tree_changes: bool,
    pub working_tree: VcsStatusLocalResultWorkingTree,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub branch_changes: Option<VcsStatusLocalResultBranchChanges>,
    pub has_upstream: bool,
    pub ahead_count: u64,
    pub behind_count: u64,
    pub ahead_of_default_count: u64,
}

fn working_tree(
    root: Option<&Path>,
    files: Vec<VcsStatusLocalResultWorkingTreeFilesItem>,
    insertions: u64,
    deletions: u64,
) -> VcsStatusLocalResultWorkingTree {
    VcsStatusLocalResultWorkingTree {
        root_path: root.map(|root| Some(root.to_string_lossy().into_owned())),
        files,
        files_omitted: None,
        file_count: None,
        files_digest: None,
        insertions,
        deletions,
    }
}

impl StatusDetails {
    fn not_a_repository() -> Self {
        Self {
            is_repo: false,
            has_origin_remote: false,
            is_default_branch: false,
            branch: None,
            head_sha: None,
            upstream_ref: None,
            has_working_tree_changes: false,
            working_tree: working_tree(None, Vec::new(), 0, 0),
            branch_changes: None,
            has_upstream: false,
            ahead_count: 0,
            behind_count: 0,
            ahead_of_default_count: 0,
        }
    }
}

/// Git's `status.showUntrackedFiles` values that show them.
const SHOWN: [&str; 6] = ["normal", "all", "true", "yes", "on", "1"];

/// What the config says about reading status. A key without a value is `None`.
struct StatusConfig {
    values: BTreeMap<String, Option<String>>,
    read: bool,
}

impl StatusConfig {
    fn parse(output: Option<(i32, String)>) -> Self {
        let read = matches!(output, Some((0 | 1, _)));
        let text = match output {
            Some((0, text)) => text,
            _ => String::new(),
        };
        let values = text
            .split('\0')
            .filter(|entry| !entry.is_empty())
            .map(|entry| match entry.split_once('\n') {
                Some((key, value)) => (key.to_owned(), Some(value.to_owned())),
                None => (entry.to_owned(), None),
            })
            .collect();
        Self { values, read }
    }

    fn value(&self, key: &str) -> Option<&str> {
        self.values.get(key)?.as_deref().map(talia_prims::js::trim)
    }

    /// Hidden untracked files could not be committed.
    fn hides_untracked(&self) -> bool {
        self.value("status.showuntrackedfiles")
            .filter(|value| !value.is_empty())
            .is_some_and(|value| !SHOWN.contains(&value.to_lowercase().as_str()))
    }

    /// Whether the config turns on the file system monitor and the untracked
    /// cache.
    fn caches(&self) -> (bool, bool) {
        let on = |key: &str| {
            let value = self.values.get(key).and_then(Option::as_deref);
            value.is_some_and(|value| value.eq_ignore_ascii_case("true"))
        };
        (on("core.fsmonitor"), on("core.untrackedcache"))
    }

    /// With weaker stat checks only a full refresh keeps the index current.
    fn refresh_reusable(&self) -> bool {
        let is = |key, wanted: &str| {
            self.value(key)
                .unwrap_or(wanted)
                .eq_ignore_ascii_case(wanted)
        };
        self.read && is("core.trustctime", "true") && is("core.checkstat", "default")
    }
}

struct IndexPaths {
    index: Option<PathBuf>,
    common_dir: Option<PathBuf>,
    root: Option<PathBuf>,
}

pub(crate) async fn is_missing_folder(path: &Path) -> bool {
    match tokio::fs::metadata(path).await {
        Ok(meta) => !meta.is_dir(),
        Err(error) => matches!(
            error.kind(),
            std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
        ),
    }
}

/// An error of a command an operation allowed to fail.
pub(crate) fn command_error(
    operation: &'static str,
    cwd: &Path,
    args: usize,
    ran: &crate::core::Ran,
    detail: impl Into<String>,
) -> Error {
    ran.failure(operation, cwd, args, detail).into()
}

impl GitDriver {
    /// `None` when `cwd` is gone or is not in a repository.
    async fn index_paths(
        &self,
        cwd: &Path,
        pin_head: bool,
    ) -> Result<Option<(IndexPaths, Option<String>)>> {
        const OPERATION: &str = "GitVcsDriver.statusDetails.indexPath";
        let read = async |args: &[&str]| {
            let exec = Exec::new(OPERATION, cwd, [&["rev-parse"], args].concat())
                .stable()
                .allow_failure();
            match self.run_git(exec).await {
                Err(error) if !error.is_cancelled() && is_missing_folder(cwd).await => Ok(None),
                result => result.map(Some),
            }
        };
        let mut args = vec![
            "--path-format=absolute",
            "--git-path",
            "index",
            "--git-common-dir",
            "--show-toplevel",
        ];
        if pin_head {
            args.extend(["--verify", "--quiet", "HEAD"]);
        }
        let Some(paths) = read(&args).await? else {
            return Ok(None);
        };
        if paths.exit_code != 0 && is_non_repository(&paths.stderr) {
            return Ok(None);
        }
        let mut fields: Vec<&str> = strip_newline(&paths.stdout).split('\n').collect();
        let is_object_id = |text: &&str| {
            matches!(text.len(), 40 | 64)
                && text
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        };
        let head = if pin_head && paths.exit_code == 0 && fields.last().is_some_and(is_object_id) {
            fields.pop().map(str::to_owned)
        } else {
            None
        };
        // `--verify` exits 1 after printing the paths on an unborn branch. Old
        // git may echo `--path-format`, and paths can hold newlines.
        let usable = (paths.exit_code == 0 || (pin_head && paths.exit_code == 1))
            && fields.len() == 3
            && fields.iter().all(|field| Path::new(field).is_absolute());
        if usable {
            let found = IndexPaths {
                index: Some(PathBuf::from(fields[0])),
                common_dir: Some(PathBuf::from(fields[1])),
                root: Some(PathBuf::from(fields[2])),
            };
            return Ok(Some((found, head)));
        }
        let Some(alone) = read(&["--git-path", "index"]).await? else {
            return Ok(None);
        };
        let found = IndexPaths {
            index: (alone.exit_code == 0).then(|| PathBuf::from(strip_newline(&alone.stdout))),
            common_dir: None,
            root: None,
        };
        Ok(Some((found, head)))
    }

    async fn status_config(&self, cwd: &Path) -> Result<StatusConfig> {
        let mut exec = Exec::new(
            "GitVcsDriver.statusDetails.config",
            cwd,
            [
                "config",
                "--null",
                "--get-regexp",
                "^(status\\.showuntrackedfiles|core\\.(trustctime|checkstat|fsmonitor|untrackedcache))$",
            ],
        )
        .allow_failure();
        // Only `git config` honors `GIT_CONFIG`; `status` reads every file.
        exec.unset.push("GIT_CONFIG");
        let output = match self.run_git(exec).await {
            Ok(ran) => Some((ran.exit_code, ran.stdout)),
            Err(error) if error.is_cancelled() => return Err(error),
            Err(_) => None,
        };
        Ok(StatusConfig::parse(output))
    }

    /// Whether the repository has any remote; only a yes is remembered, so a
    /// remote added elsewhere shows on the next read.
    pub(crate) async fn has_any_remote(&self, cwd: &Path) -> Result<bool> {
        let paths = match self.repository_paths(cwd).await {
            Err(error) if error.is_cancelled() => return Err(error),
            paths => paths.ok().flatten(),
        };
        match paths {
            Some(paths) => self.common_dir_has_remote(&paths.common_dir).await,
            None => Ok(!self.remote_names(cwd).await?.is_empty()),
        }
    }

    async fn common_dir_has_remote(&self, common_dir: &Path) -> Result<bool> {
        let clock = self.clock.as_ref();
        let key = common_dir.to_owned();
        if let Some(found) = self.status.has_remote.get(clock, &key) {
            return Ok(found);
        }
        let exec = Exec::new(
            "GitVcsDriver.statusDetails.primaryRemoteExists",
            Self::folder_of(common_dir),
            [
                OsString::from("--git-dir"),
                common_dir.into(),
                "remote".into(),
            ],
        )
        .allow_failure();
        let ran = self.run_git(exec).await?;
        let found = ran.exit_code == 0 && !ran.stdout.is_empty();
        if found {
            self.status
                .has_remote
                .put(clock, key, true, STATIC_CACHE_TTL);
        }
        Ok(found)
    }

    async fn cached_default_branch(&self, common_dir: &Path) -> Result<Option<String>> {
        let clock = self.clock.as_ref();
        let key = common_dir.to_owned();
        if let Some(found) = self.status.default_branch.get(clock, &key) {
            return Ok(found);
        }
        let found = self
            .primary_default_branch(Self::folder_of(common_dir), Some(common_dir), None)
            .await?;
        self.status
            .default_branch
            .put(clock, key, found.clone(), STATIC_CACHE_TTL);
        Ok(found)
    }

    /// Forgets what status remembers of `cwd`'s remotes, after they may have
    /// changed.
    pub async fn invalidate_status(&self, cwd: &Path) -> Result<()> {
        let key = match self.common_dir(cwd).await {
            Ok(Some(common)) => common,
            Err(error) if error.is_cancelled() => return Err(error),
            _ => resolve_path(cwd, ""),
        };
        self.status.default_branch.remove(&key);
        self.status.has_remote.remove(&key);
        Ok(())
    }

    async fn remote_and_default(
        &self,
        cwd: &Path,
        common_dir: Option<&Path>,
    ) -> Result<(bool, Option<String>)> {
        let has_remote = match common_dir {
            Some(common) => self.common_dir_has_remote(common).await,
            None => self.remote_names(cwd).await.map(|names| !names.is_empty()),
        };
        let has_remote = or_default(has_remote)?;
        if !has_remote {
            return Ok((false, None));
        }
        let default = match common_dir {
            Some(common) => self.cached_default_branch(common).await,
            None => self.primary_default_branch(cwd, None, None).await,
        };
        Ok((true, or_default(default)?))
    }

    async fn numstat(
        &self,
        cwd: &Path,
        reference: &str,
        env: &crate::process::Env,
        config: &[OsString],
    ) -> Result<crate::core::Ran> {
        let mut args = config.to_vec();
        args.extend(["diff-index", "-M", "--numstat", "-z", reference, "--"].map(OsString::from));
        let exec = Exec::new("GitVcsDriver.statusDetails.numstat", cwd, args)
            .stable()
            .env(env)
            .allow_failure()
            .max_output(METADATA_MAX_OUTPUT_BYTES);
        self.run_git(exec).await
    }

    pub(crate) async fn empty_tree(&self, cwd: &Path) -> Result<String> {
        let exec = Exec::new(
            "GitVcsDriver.review.emptyTree",
            cwd,
            ["hash-object", "-t", "tree", "/dev/null"],
        );
        Ok(talia_prims::js::trim(&self.stdout(exec).await?).to_owned())
    }

    /// The changes of the work tree against `reference`, by plumbing: porcelain
    /// `diff` rewrites the index despite `GIT_OPTIONAL_LOCKS=0`.
    async fn work_tree_stats(
        &self,
        cwd: &Path,
        reference: &str,
        env: &crate::process::Env,
        config: &[OsString],
    ) -> Result<Vec<parse::Stat>> {
        let mut ran = self.numstat(cwd, reference, env, config).await?;
        if ran.exit_code != 0 && is_unborn_head(&ran.stderr) {
            let empty = self.empty_tree(cwd).await?;
            let hardened = WORKSPACE_HARDENED_CONFIG.map(OsString::from);
            ran = self.numstat(cwd, &empty, env, &hardened).await?;
        }
        if ran.exit_code != 0 {
            return Err(command_error(
                "GitVcsDriver.statusDetails.numstat",
                cwd,
                6,
                &ran,
                "git diff-index HEAD --numstat failed.",
            ));
        }
        Ok(parse_numstat_records(&ran.stdout).files)
    }

    /// The working tree, the branch and how far it is from its upstream, from
    /// what is on disk. Nothing is fetched.
    pub async fn status_details_local(
        &self,
        cwd: &Path,
        options: LocalStatusOptions,
    ) -> Result<StatusDetails> {
        // Pin the parallel diff to the commit the merge base is compared with.
        let pin_head = options.include_branch_changes;
        let include_numstat = pin_head || options.include_numstat;
        let (config, paths) =
            tokio::join!(self.status_config(cwd), self.index_paths(cwd, pin_head));
        let config = config?;
        let Some((paths, pinned_head)) = paths? else {
            return Ok(StatusDetails::not_a_repository());
        };
        let index = paths.index.as_ref().map(|index| cwd.join(index));
        if let Some(index) = &index {
            let lock = index::lock_path(index);
            let error = |detail: &str| {
                Error::from(GitCommandError::new(
                    "GitVcsDriver.statusDetails.indexPath",
                    "git",
                    cwd,
                    detail,
                ))
            };
            // Status succeeds while locked, running LFS filters over and over.
            match tokio::fs::try_exists(&lock).await {
                Ok(false) => {}
                Ok(true) => {
                    return Err(error(
                        "Git index is locked. Status will resume when the index lock is removed.",
                    ));
                }
                Err(_) => return Err(error("Failed to check the Git index lock.")),
            }
        }
        let repository = match (&paths.common_dir, &paths.root) {
            (Some(common), Some(root)) => Some((
                crate::driver::real_path(common).await,
                Some(resolve_path(root, "")),
            )),
            _ => match self.repository_paths(cwd).await {
                Ok(found) => found.map(|found| (found.common_dir, found.worktree_root)),
                Err(error) if error.is_cancelled() => return Err(error),
                Err(_) => None,
            },
        };
        let common_dir = repository.as_ref().map(|(common, _)| common.as_path());
        let root = repository.as_ref().and_then(|(_, root)| root.as_deref());

        // Each reader hashes every stat-stale file itself, through LFS filters.
        let lfs = self.private_lfs(common_dir).await;
        let env = lfs.env(&self.vcs.settings.env);
        let status = async {
            let refreshed = match &index {
                Some(index) => {
                    self.save_index_refresh(cwd, index, &env, config.refresh_reusable())
                        .await
                }
                None => index::Saved::Refreshed,
            };
            let skipped = refreshed == index::Saved::Skipped;
            // Read after the refresh: the index can gain a gitlink meanwhile.
            // Only the work tree's own status may use the caches.
            let cached = !options.include_divergence && config.refresh_reusable();
            let scan = match (&index, root) {
                (Some(index), Some(root)) if cached => {
                    self.scan_config(cwd, root, index, config.caches()).await
                }
                _ => WORKSPACE_HARDENED_CONFIG.map(OsString::from).to_vec(),
            };
            let mut args = scan.clone();
            args.extend(["status", "--porcelain=2", "--branch", "-z"].map(OsString::from));
            if config.hides_untracked() {
                args.push("--untracked-files=normal".into());
            }
            if !options.include_divergence {
                args.push("--no-ahead-behind".into());
            }
            let started = self.clock.monotonic();
            let read = Exec::new("GitVcsDriver.statusDetails.status", cwd, &args)
                .stable()
                .env(&env)
                .allow_failure()
                .max_output(METADATA_MAX_OUTPUT_BYTES);
            let reference = pinned_head.as_deref().unwrap_or("HEAD");
            let stats = async {
                if include_numstat {
                    self.work_tree_stats(cwd, reference, &env, &scan).await
                } else {
                    Ok(Vec::new())
                }
            };
            let (status, stats) = tokio::join!(self.run_git(read), stats);
            if skipped
                && let Some(index) = &index
                && self.clock.monotonic().saturating_sub(started) >= INDEX_REFRESH_SLOW_READ
            {
                self.status.index.forget(index);
            }
            Ok::<_, Error>((status, stats, skipped, args.len()))
        };
        let (status, remote) = tokio::join!(status, self.remote_and_default(cwd, common_dir));
        let (status, stats, skipped, argument_count) = status?;
        let (has_remote, default_branch) = remote?;
        let status = match status {
            Err(error) if !error.is_cancelled() && is_missing_folder(cwd).await => {
                return Ok(StatusDetails::not_a_repository());
            }
            status => status?,
        };
        if status.exit_code != 0 {
            if is_non_repository(&status.stderr) {
                return Ok(StatusDetails::not_a_repository());
            }
            return Err(command_error(
                "GitVcsDriver.statusDetails.status",
                cwd,
                argument_count,
                &status,
                "Git status failed.",
            ));
        }

        let mut read = parse::Porcelain::parse(&status.stdout, options.include_divergence);
        if let Some(marker) = read.marker.take() {
            // git also accepts `(detached)` as a branch name.
            let branch = or_default(self.head_branch(cwd).await)?;
            read.branch = branch.filter(|branch| *branch == marker);
        }
        // git omits `branch.ab` when the upstream ref is gone, and also on an
        // unborn branch, which can still track a fetched one.
        if !read.has_divergence && !read.unborn {
            read.upstream = None;
        }

        // A checkout or commit since `rev-parse` invalidates the pinned diff.
        let stats = if pinned_head.is_some() && pinned_head != read.head {
            let hardened = WORKSPACE_HARDENED_CONFIG.map(OsString::from);
            self.work_tree_stats(cwd, "HEAD", &env, &hardened).await?
        } else {
            stats?
        };
        lfs.remove().await;
        let mut totals: Vec<(String, u64, u64)> = Vec::new();
        for stat in stats {
            // A skipped refresh can leave a touched file looking changed.
            if skipped
                && stat.additions == 0
                && stat.deletions == 0
                && !read.changed.contains(&stat.path)
            {
                if let Some(index) = &index {
                    self.status.index.forget(index);
                }
                continue;
            }
            match totals.iter_mut().find(|(path, ..)| *path == stat.path) {
                Some((_, insertions, deletions)) => {
                    *insertions += stat.additions;
                    *deletions += stat.deletions;
                }
                None => totals.push((stat.path, stat.additions, stat.deletions)),
            }
        }
        let insertions = totals.iter().map(|t| t.1).sum();
        let deletions = totals.iter().map(|t| t.2).sum();

        let is_default = read
            .branch
            .as_deref()
            .is_some_and(|branch| match &default_branch {
                Some(default) => branch == default,
                None => branch == "main" || branch == "master",
            });
        let needs_fallback_ahead =
            options.include_divergence && read.upstream.is_none() && read.branch.is_some();
        let needs_ahead_of_default =
            options.include_divergence && read.branch.is_some() && !is_default;
        let base_ahead = async {
            match &read.branch {
                Some(branch) if needs_fallback_ahead || needs_ahead_of_default => {
                    or_default(self.ahead_of_base(cwd, branch, "HEAD").await)
                }
                _ => Ok(0),
            }
        };
        let branch_changes = async {
            if !options.include_branch_changes {
                return Ok(None);
            }
            // Status counted these if it compared the same folder and commit.
            let counted = root == Some(cwd) && pinned_head == read.head;
            let lfs = self.private_lfs(common_dir).await;
            let env = lfs.env(&self.vcs.settings.env);
            let seen = branch::Seen {
                untracked: &read.untracked,
                head: read.head.as_deref(),
                totals: counted.then_some((insertions, deletions)),
                lfs: &env,
            };
            let top = root.unwrap_or(cwd);
            let changes = self
                .branch_change_totals(top, read.branch.as_deref(), seen)
                .await;
            lfs.remove().await;
            changes
        };
        let (base_ahead, branch_changes) = tokio::join!(base_ahead, branch_changes);
        let (base_ahead, branch_changes) = (base_ahead?, branch_changes?);

        let mut ahead_count = read.ahead;
        let mut behind_count = read.behind;
        if needs_fallback_ahead {
            ahead_count = base_ahead;
            behind_count = 0;
        }

        let status_of = |path: &str| {
            let status = read.statuses.get(path)?;
            Some(Some((*status).to_owned()))
        };
        let file = |path: &str, insertions, deletions| VcsStatusLocalResultWorkingTreeFilesItem {
            path: path.to_owned(),
            insertions,
            deletions,
            status: status_of(path),
        };
        let mut files: Vec<VcsStatusLocalResultWorkingTreeFilesItem> = totals
            .iter()
            .map(|(path, insertions, deletions)| file(path, *insertions, *deletions))
            .collect();
        for path in &read.changed {
            if !totals.iter().any(|(listed, ..)| listed == path) {
                files.push(file(path, 0, 0));
            }
        }
        files.sort_by(|a, b| talia_prims::collate::locale_compare(&a.path, &b.path));

        Ok(StatusDetails {
            is_repo: true,
            has_origin_remote: has_remote,
            is_default_branch: is_default,
            has_working_tree_changes: read.has_changes,
            working_tree: working_tree(root, files, insertions, deletions),
            branch_changes,
            has_upstream: read.upstream.is_some(),
            branch: read.branch,
            head_sha: read.head.filter(|head| !head.is_empty()),
            upstream_ref: read.upstream,
            ahead_count,
            behind_count,
            ahead_of_default_count: if needs_ahead_of_default {
                base_ahead
            } else {
                0
            },
        })
    }

    /// The branch `HEAD` names, or `None` when detached or unreadable.
    pub(crate) async fn head_branch(&self, cwd: &Path) -> Result<Option<String>> {
        let exec = Exec::new(
            "GitVcsDriver.statusDetails.markerBranch",
            cwd,
            ["symbolic-ref", "--quiet", "HEAD"],
        )
        .timeout(Duration::from_secs(5))
        .allow_failure();
        let ran = self.run_git(exec).await?;
        Ok((ran.exit_code == 0)
            .then(|| parse::branch_of_head_ref(&ran.stdout))
            .flatten())
    }

    /// The branch and its counts, with the upstream fetched when it is due and
    /// then the working tree (`statusDetails`).
    pub async fn status_details(
        &self,
        cwd: &Path,
        options: LocalStatusOptions,
    ) -> Result<StatusDetails> {
        match self.refresh_upstream_if_stale(cwd, None, false).await {
            Err(error) if error.is_cancelled() => return Err(error),
            Err(error) if !is_missing_folder(cwd).await => {
                tracing::warn!(%error, "could not refresh the upstream");
            }
            _ => {}
        }
        self.status_details_local(cwd, options).await
    }
}

/// `Effect.orElseSucceed`, which does not swallow a cancel.
pub(crate) fn or_default<T: Default>(result: Result<T>) -> Result<T> {
    match result {
        Err(error) if !error.is_cancelled() => Ok(T::default()),
        result => result,
    }
}
