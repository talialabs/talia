//! Checking out a change request: the fetches, remotes and upstreams, and the
//! move of a checkout onto a newer head that loses nothing (`fetchRemoteBranch`,
//! `ensureRemote`, `refreshCheckedOutBranch` and their neighbours in
//! `GitVcsDriverCore.ts`).

use std::fs::{self, FileTimes};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::Duration;

use regex::Regex;
use talia_prims::js::trim as js_trim;
use tokio_util::sync::CancellationToken;

use crate::core::{Exec, classify_git_failure, failure_detail};
use crate::driver::{GitDriver, resolve_path};
use crate::error::{Error, GitCommandError, Result};
use crate::worktrees::{BranchOperations, fetch_failure_detail, refuse_option_like};

const FETCH_TIMEOUT: Duration = Duration::from_secs(5 * 60);
const PROBE_TIMEOUT: Duration = Duration::from_secs(5);
/// Where the commit that a rewritten head replaced is kept.
const PREVIOUS_HEAD: &str = "refs/t3code/pre-refresh";

const CREATE_BRANCH: BranchOperations = BranchOperations {
    create: "GitVcsDriver.createBranch",
    resolve: "GitVcsDriver.createBranch.resolveStartPoint",
    track: "GitVcsDriver.createBranch.track",
    fallback: "git branch create failed",
};
const MATERIALIZE: BranchOperations = BranchOperations {
    create: "GitVcsDriver.fetchRemoteBranch.materialize",
    resolve: "GitVcsDriver.fetchRemoteBranch.materialize.resolveStartPoint",
    track: "GitVcsDriver.fetchRemoteBranch.materialize.track",
    fallback: "git branch create failed",
};

static FETCH_URL: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^([^\t]+)\t(.+) \(fetch\)(?:\s+\[[^\]]+\])?$").ok());
static NO_MAPPING: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(
        r"(?m)^fatal: cannot set up tracking information; starting point '.+' is not a branch$",
    )
    .ok()
});

/// How a move of a checked out branch went.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refreshed {
    /// The files changed.
    pub moved: bool,
    /// The checkout is at the commit that was asked for.
    pub on_target: bool,
}

impl Refreshed {
    const LEFT: Self = Self {
        moved: false,
        on_target: false,
    };
}

/// Which branch to move where.
#[derive(Clone, Copy, Debug)]
pub struct Refresh<'a> {
    /// Only while this one is checked out.
    pub branch: Option<&'a str>,
    pub target: &'a str,
    /// A checkout at exactly this commit may leave it behind: it was published,
    /// so nothing in it is only here.
    pub reset_from: Option<&'a str>,
}

/// `sanitizeRemoteName`
fn remote_name(wanted: &str) -> String {
    let mut name = String::new();
    for c in js_trim(wanted).chars() {
        if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
            name.push(c);
        } else if !name.ends_with('\0') {
            name.push('\0');
        }
    }
    let name = name.replace('\0', "-");
    match name.trim_matches('-') {
        "" => "fork".to_owned(),
        name => name.to_owned(),
    }
}

/// The fetch URL of each remote in `git remote -v`, in its order.
fn fetch_urls(listing: &str) -> Vec<(&str, &str)> {
    listing
        .split('\n')
        .filter_map(|line| {
            let line = line.strip_suffix('\r').unwrap_or(line);
            let groups = FETCH_URL.as_ref()?.captures(line)?;
            Some((groups.get(1)?.as_str(), groups.get(2)?.as_str()))
        })
        .collect()
}

/// The name `preferred` gets as a new remote beside those of `git remote -v`.
pub fn free_remote_name(listing: &str, preferred: &str) -> String {
    let known = fetch_urls(listing);
    let taken = |name: &str| known.iter().any(|(known, _)| *known == name);
    let preferred = remote_name(preferred);
    let mut name = preferred.clone();
    let mut suffix = 1;
    while taken(&name) {
        name = format!("{preferred}-{suffix}");
        suffix += 1;
    }
    name
}

/// `index.lock` as a copy of the index: while it is there no other git can
/// switch, merge or reset. Removed unless it became the index.
struct LockedIndex {
    lock: PathBuf,
    index: PathBuf,
    held: bool,
}

impl LockedIndex {
    fn take(index: PathBuf) -> io::Result<Self> {
        let mut lock = index.clone().into_os_string();
        lock.push(".lock");
        let lock = PathBuf::from(lock);
        let mut to = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&lock)?;
        let locked = Self {
            lock,
            index,
            held: true,
        };
        let mut from = fs::File::open(&locked.index)?;
        io::copy(&mut from, &mut to)?;
        let was = from.metadata()?;
        to.set_permissions(was.permissions())?;
        // With a newer stamp git would trust entries that changed in the same
        // moment, and overwrite an edit.
        to.set_times(
            FileTimes::new()
                .set_accessed(was.accessed()?)
                .set_modified(was.modified()?),
        )?;
        Ok(locked)
    }

    fn commit(&mut self) -> io::Result<()> {
        fs::rename(&self.lock, &self.index)?;
        self.held = false;
        Ok(())
    }
}

impl Drop for LockedIndex {
    fn drop(&mut self) {
        if self.held
            && let Err(error) = fs::remove_file(&self.lock)
        {
            tracing::debug!(%error, "could not remove the index lock");
        }
    }
}

fn lock_failed(cwd: &Path, error: &io::Error) -> Error {
    GitCommandError {
        cause: Some(Box::new(("Error", error.to_string()))),
        ..GitCommandError::new(
            "GitVcsDriver.refreshCheckedOutBranch.lockIndex",
            "lock index",
            cwd,
            "Git index is locked by another command.",
        )
    }
    .into()
}

impl GitDriver {
    /// The commit `revision` names.
    pub async fn resolve_commit(&self, cwd: &Path, revision: &str) -> Result<String> {
        let commit = format!("{revision}^{{commit}}");
        let exec = Exec::new(
            "GitVcsDriver.resolveCommit",
            cwd,
            ["rev-parse", "--verify", &commit],
        );
        Ok(js_trim(&self.stdout(exec).await?).to_owned())
    }

    /// `origin`, else the first remote; an error without any.
    pub async fn primary_remote_name(&self, cwd: &Path) -> Result<String> {
        let found = self.primary_remote_of_any(cwd).await?;
        found.ok_or_else(|| {
            GitCommandError {
                argument_count: Some(1),
                ..GitCommandError::new(
                    "GitVcsDriver.resolvePrimaryRemoteName",
                    "git",
                    cwd,
                    "No git remote is configured for this repository.",
                )
            }
            .into()
        })
    }

    /// Whether a file git knows of was changed: a branch switch could lose that.
    pub async fn has_tracked_changes(&self, cwd: &Path) -> Result<bool> {
        let exec = Exec::new(
            "GitManager.preparePullRequestThread.trackedChanges",
            cwd,
            ["status", "--porcelain", "--untracked-files=no"],
        );
        Ok(!js_trim(&self.stdout(exec).await?).is_empty())
    }

    /// Makes a branch, tracking `start` when that is a remote's. An existing
    /// branch is an error.
    pub async fn create_branch(&self, cwd: &Path, branch: &str, start: &str) -> Result<()> {
        refuse_option_like(CREATE_BRANCH.create, cwd, start)?;
        let done = self
            .create_tracked_branch(&CREATE_BRANCH, cwd, branch, start)
            .await;
        self.invalidate_refs(cwd).await;
        done
    }

    async fn create_tracked_branch(
        &self,
        operations: &BranchOperations,
        cwd: &Path,
        branch: &str,
        start: &str,
    ) -> Result<()> {
        self.create_branch_at(operations, cwd, branch, start)
            .await?;
        self.track_start_point(operations, cwd, branch, start).await
    }

    /// Fetches `ref` of a remote into `branch`, which follows it even when that
    /// is no fast-forward. Git refuses a branch that is checked out.
    pub async fn fetch_ref_into_branch(
        &self,
        cwd: &Path,
        remote: Option<&str>,
        reference: &str,
        branch: &str,
    ) -> Result<()> {
        let remote = self.remote_or_primary(cwd, remote).await?;
        let refspec = format!("+{reference}:refs/heads/{branch}");
        let exec = Exec::new(
            "GitVcsDriver.fetchRefIntoBranch",
            cwd,
            ["fetch", "--quiet", "--no-tags", "--", &remote, &refspec],
        )
        .fallback("git fetch ref into branch failed");
        let done = self.run_git(exec).await.map(drop);
        self.invalidate_refs(cwd).await;
        done
    }

    async fn remote_or_primary(&self, cwd: &Path, remote: Option<&str>) -> Result<String> {
        match remote {
            Some(remote) => Ok(remote.to_owned()),
            None => self.primary_remote_name(cwd).await,
        }
    }

    /// Fetches `ref` of a remote and returns its commit. No branch moves.
    pub async fn fetch_ref_commit(
        &self,
        cwd: &Path,
        remote: Option<&str>,
        reference: &str,
    ) -> Result<String> {
        let remote = self.remote_or_primary(cwd, remote).await?;
        // Not `FETCH_HEAD`, which any other fetch here can replace.
        let private = format!("refs/t3/fetch-ref/{}", self.ids.v4());
        let refspec = format!("+{reference}:{private}");
        let exec = Exec::new(
            "GitVcsDriver.fetchRefCommit",
            cwd,
            [
                "fetch",
                "--quiet",
                "--no-tags",
                "--no-write-fetch-head",
                "--",
                &remote,
                &refspec,
            ],
        )
        .fallback("git fetch ref failed");
        let found = match self.run_git(exec).await {
            Ok(_) => self.resolve_commit(cwd, &private).await,
            Err(error) => Err(error),
        };
        // Also when the fetch was cancelled.
        let cleanup = self.with_cancel(CancellationToken::new());
        let exec = Exec::new(
            "GitVcsDriver.fetchRefCommit.dropRef",
            cwd,
            ["update-ref", "-d", &private],
        )
        .allow_failure();
        if let Err(error) = cleanup.run_git(exec).await {
            tracing::warn!(%error, "could not remove a fetched ref");
        }
        found
    }

    /// Fetches a remote's branch and makes `local` of it, or moves `local`
    /// there by force (`fetchRemoteBranch`).
    pub async fn fetch_into_local_branch(
        &self,
        cwd: &Path,
        remote: &str,
        branch: &str,
        local: &str,
    ) -> Result<()> {
        let target = format!("refs/remotes/{remote}/{branch}");
        let refspec = format!("+refs/heads/{branch}:{target}");
        let done = async {
            let exec = Exec::new(
                "GitVcsDriver.fetchRemoteBranch.fetch",
                cwd,
                ["fetch", "--quiet", "--no-tags", "--", remote, &refspec],
            );
            self.run_git(exec).await?;
            if !self.branch_exists(cwd, local).await? {
                return self
                    .create_tracked_branch(&MATERIALIZE, cwd, local, &target)
                    .await;
            }
            let exec = Exec::new(
                MATERIALIZE.create,
                cwd,
                ["branch", "--force", "--", local, &target],
            )
            .writes_shared_config();
            self.run_git(exec).await.map(drop)
        }
        .await;
        self.invalidate_refs(cwd).await;
        done
    }

    /// Fetches a remote's branch into its remote-tracking ref.
    pub async fn fetch_tracking_branch(
        &self,
        cwd: &Path,
        remote: &str,
        branch: &str,
    ) -> Result<()> {
        const OPERATION: &str = "GitVcsDriver.fetchRemoteTrackingBranch";
        let refspec = format!("+refs/heads/{branch}:refs/remotes/{remote}/{branch}");
        let args = ["fetch", "--quiet", "--no-tags", "--", remote, &refspec];
        let exec = Exec::new(OPERATION, cwd, args)
            .stable()
            .timeout(FETCH_TIMEOUT)
            .allow_failure();
        let ran = self.run_git(exec).await;
        self.invalidate_refs(cwd).await;
        let ran = ran?;
        if ran.exit_code == 0 {
            return Ok(());
        }
        let reason = classify_git_failure(&ran.stderr);
        let detail = fetch_failure_detail(&ran.stderr).unwrap_or_else(|| failure_detail(reason));
        Err(GitCommandError {
            reason,
            ..ran.failure(OPERATION, cwd, args.len(), detail)
        }
        .into())
    }

    /// Has `branch` track `remote_branch` of `remote`, which must be fetched.
    pub async fn set_branch_upstream(
        &self,
        cwd: &Path,
        branch: &str,
        remote: &str,
        remote_branch: &str,
    ) -> Result<()> {
        let done = self
            .set_branch_upstream_inner(cwd, branch, remote, remote_branch)
            .await;
        self.invalidate_refs(cwd).await;
        done
    }

    async fn set_branch_upstream_inner(
        &self,
        cwd: &Path,
        branch: &str,
        remote: &str,
        remote_branch: &str,
    ) -> Result<()> {
        let upstream = format!("refs/remotes/{remote}/{remote_branch}");
        let set = || {
            Exec::new(
                "GitVcsDriver.setBranchUpstream",
                cwd,
                ["branch", "--set-upstream-to", &upstream, "--", branch],
            )
            .stable()
            .writes_shared_config()
        };
        let first = self.run_git(set().allow_failure()).await?;
        if first.exit_code == 0 {
            return Ok(());
        }
        if NO_MAPPING
            .as_ref()
            .is_some_and(|refusal| refusal.is_match(&first.stderr))
        {
            // Git wants a fetch mapping even for a ref that is there. A glob,
            // since an exact one fails every fetch once the branch is deleted.
            let key = format!("remote.{remote}.fetch");
            let mapping =
                format!("+refs/heads/{remote_branch}*:refs/remotes/{remote}/{remote_branch}*");
            self.retry_config_locked(|| {
                Exec::new(
                    "GitVcsDriver.setBranchUpstream.addFetchMapping",
                    cwd,
                    ["config", "--add", &key, &mapping],
                )
                .stable()
                .writes_shared_config()
            })
            .await?;
        }
        self.retry_config_locked(set).await
    }

    /// The remote of the repository at `url`, added when there is none. Two
    /// URLs are the same repository when `key` says the same of both.
    pub async fn ensure_remote(
        &self,
        cwd: &Path,
        preferred: &str,
        url: &str,
        key: &(dyn Fn(&str) -> String + Sync),
    ) -> Result<String> {
        let done = self.ensure_remote_inner(cwd, preferred, url, key).await;
        self.invalidate_refs(cwd).await;
        done
    }

    async fn ensure_remote_inner(
        &self,
        cwd: &Path,
        preferred: &str,
        url: &str,
        key: &(dyn Fn(&str) -> String + Sync),
    ) -> Result<String> {
        let wanted = key(url);
        let list = async || {
            let exec = Exec::new(
                "GitVcsDriver.ensureRemote.listRemoteUrls",
                cwd,
                ["remote", "-v"],
            );
            self.stdout(exec).await
        };
        let matching = |listing: &str| {
            fetch_urls(listing)
                .into_iter()
                .find(|(_, url)| key(url) == wanted)
                .map(|(name, _)| name.to_owned())
        };
        let listing = list().await?;
        if let Some(known) = matching(&listing) {
            return Ok(known);
        }
        let name = free_remote_name(&listing, preferred);
        let added = self
            .retry_config_locked(|| {
                Exec::new(
                    "GitVcsDriver.ensureRemote.add",
                    cwd,
                    ["remote", "add", "--", &name, url],
                )
                .stable()
                .writes_shared_config()
            })
            .await;
        match added {
            Ok(()) => Ok(name),
            Err(error) if error.is_cancelled() => Err(error),
            // Another checkout of the same fork may have added it meanwhile.
            Err(error) => matching(&list().await?).ok_or(error),
        }
    }

    /// Notes which change request a branch was checked out for.
    pub async fn mark_change_request(&self, cwd: &Path, branch: &str, url: &str) -> Result<()> {
        let key = format!("branch.{branch}.t3-pull-request");
        self.write_config(cwd, &key, url).await
    }

    async fn head_ref(&self, cwd: &Path) -> Result<Option<String>> {
        let exec = Exec::new(
            "GitVcsDriver.refreshCheckedOutBranch.headRef",
            cwd,
            ["symbolic-ref", "--quiet", "HEAD"],
        )
        .timeout(PROBE_TIMEOUT)
        .allow_failure();
        let ran = self.run_git(exec).await?;
        Ok((ran.exit_code == 0).then(|| js_trim(&ran.stdout).to_owned()))
    }

    /// Whether a `git status` finds nothing. One that fails found something.
    async fn finds_nothing(&self, cwd: &Path, args: &[&str]) -> Result<bool> {
        let hardened = [
            "-c",
            "core.fsmonitor=false",
            "-c",
            "core.untrackedCache=false",
            "-c",
            "status.showUntrackedFiles=normal",
        ];
        let exec = Exec::new(
            "GitVcsDriver.refreshCheckedOutBranch.status",
            cwd,
            hardened.iter().chain(args).copied(),
        )
        .max_output(1)
        .truncate();
        match self.run_git(exec).await {
            Ok(ran) => Ok(ran.stdout.is_empty() && !ran.stdout_truncated),
            Err(error) if error.is_cancelled() => Err(error),
            Err(_) => Ok(false),
        }
    }

    async fn is_clean_with_submodules(&self, cwd: &Path) -> Result<bool> {
        // Asked of HEAD, as sparse patterns can leave the file out.
        let exec = Exec::new(
            "GitVcsDriver.findSubmodules",
            cwd,
            ["ls-tree", "-z", "HEAD", "--", ":/.gitmodules"],
        );
        let has_submodules = !self.stdout(exec).await?.is_empty();
        let ignore = match has_submodules {
            true => "--ignore-submodules=dirty",
            false => "--ignore-submodules=none",
        };
        if !self
            .finds_nothing(cwd, &["status", "--porcelain", ignore])
            .await?
        {
            return Ok(false);
        }
        // A parent does not look into nested ones, so each is asked itself.
        let inner = format!("git status --porcelain {ignore}");
        let each = ["submodule", "foreach", "--quiet", "--recursive", &inner];
        Ok(!has_submodules || self.finds_nothing(cwd, &each).await?)
    }

    /// Moves the checkout and its branch to `target`, if that loses nothing: a
    /// checkout with changes stays, and so does one with commits that the
    /// target does not have, unless it is at `reset_from`. That commit is then
    /// kept under a ref.
    pub async fn refresh_checked_out_branch(
        &self,
        cwd: &Path,
        refresh: Refresh<'_>,
    ) -> Result<Refreshed> {
        let done = self.refresh_checked_out_branch_inner(cwd, refresh).await;
        self.invalidate_refs(cwd).await;
        done
    }

    async fn refresh_checked_out_branch_inner(
        &self,
        cwd: &Path,
        refresh: Refresh<'_>,
    ) -> Result<Refreshed> {
        let Refresh {
            branch,
            target,
            reset_from,
        } = refresh;
        let wanted = branch.map(|branch| format!("refs/heads/{branch}"));
        let head = self.resolve_commit(cwd, "HEAD").await?;
        if head == target {
            // Another branch can be at the same commit, and a switch can come
            // between two reads.
            let on_target = match &wanted {
                None => true,
                Some(wanted) => {
                    self.head_ref(cwd).await?.as_ref() == Some(wanted)
                        && self.resolve_commit(cwd, wanted).await? == target
                        && self.head_ref(cwd).await?.as_ref() == Some(wanted)
                }
            };
            return Ok(Refreshed {
                moved: false,
                on_target,
            });
        }
        if !self.is_clean_with_submodules(cwd).await? {
            return Ok(Refreshed::LEFT);
        }
        let exec = Exec::new(
            "GitVcsDriver.refreshCheckedOutBranch.isAncestor",
            cwd,
            ["merge-base", "--is-ancestor", &head, target],
        )
        .allow_failure();
        let forward = self.run_git(exec).await?.exit_code == 0;
        if !forward && reset_from != Some(head.as_str()) {
            return Ok(Refreshed::LEFT);
        }

        let real = tokio::fs::canonicalize(cwd)
            .await
            .map_err(|error| lock_failed(cwd, &error))?;
        let exec = Exec::new(
            "GitVcsDriver.refreshCheckedOutBranch.indexPath",
            cwd,
            ["rev-parse", "--git-path", "index"],
        );
        let index = resolve_path(&real, js_trim(&self.stdout(exec).await?));
        let mut locked = tokio::task::spawn_blocking(move || LockedIndex::take(index))
            .await
            .unwrap_or_else(|error| Err(io::Error::other(error)))
            .map_err(|error| lock_failed(cwd, &error))?;
        // From here on HEAD stays where it is.
        let head_ref = self.head_ref(cwd).await?;
        if self.resolve_commit(cwd, "HEAD").await? != head
            || (wanted.is_some() && head_ref != wanted)
        {
            return Ok(Refreshed::LEFT);
        }
        if !forward {
            let exec = Exec::new(
                "GitVcsDriver.refreshCheckedOutBranch.keepPrevious",
                cwd,
                ["update-ref", PREVIOUS_HEAD, &head],
            )
            .fallback("git failed to record the previous checkout commit");
            self.run_git(exec).await?;
        }
        // A cancel must not leave the files, the branch and the index apart.
        let git = self.with_cancel(CancellationToken::new());
        git.read_tree(cwd, &locked, &head, target).await?;
        let message = format!("refresh: moving to {target}");
        let mut args = vec!["update-ref", "-m", &message];
        match &head_ref {
            Some(name) => args.push(name),
            None => args.extend(["--no-deref", "HEAD"]),
        }
        args.extend([target, &head]);
        let exec = Exec::new("GitVcsDriver.refreshCheckedOutBranch.moveRef", cwd, args)
            .fallback("git failed to move the branch onto the pull request head");
        if let Err(error) = git.run_git(exec).await {
            if let Err(error) = git.read_tree(cwd, &locked, target, &head).await {
                tracing::warn!(%error, "could not put a checkout back");
            }
            return Err(error);
        }
        locked.commit().map_err(|error| lock_failed(cwd, &error))?;
        Ok(Refreshed {
            moved: true,
            on_target: true,
        })
    }

    /// A two-way merge in the locked index: it refuses to overwrite an edit
    /// made since the checkout was found clean.
    async fn read_tree(
        &self,
        cwd: &Path,
        locked: &LockedIndex,
        from: &str,
        to: &str,
    ) -> Result<()> {
        let exec = Exec::new(
            "GitVcsDriver.refreshCheckedOutBranch.move",
            cwd,
            ["read-tree", "-m", "-u", from, to],
        )
        .var("GIT_INDEX_FILE", locked.lock.as_os_str())
        .no_timeout()
        .fallback("git failed to move the checkout onto the pull request head");
        self.run_git(exec).await.map(drop)
    }
}

#[cfg(test)]
mod tests {
    use super::{fetch_urls, remote_name};

    #[test]
    fn remote_names() {
        for (wanted, name) in [
            ("octo", "octo"),
            (" a b/c ", "a-b-c"),
            ("--x--", "x"),
            ("ä", "fork"),
            ("a--b", "a--b"),
            ("", "fork"),
        ] {
            assert_eq!(remote_name(wanted), name, "{wanted}");
        }
    }

    #[test]
    fn urls_of_remotes() {
        let listing =
            "a\tgit@h:x/y.git (fetch) [blob:none]\na\tother (push)\nb\t/srv/a b (fetch)\n";
        assert_eq!(
            fetch_urls(listing),
            [("a", "git@h:x/y.git"), ("b", "/srv/a b")]
        );
    }
}
