//! Where a branch is pushed, and the push (`resolvePushDestination` and
//! `pushCurrentBranch`).

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::Path;
use std::time::Duration;

use crate::core::{Exec, classify_git_failure, failure_detail};
use crate::driver::GitDriver;
use crate::error::{Error, GitCommandError, GitFailureReason, Result};
use crate::status::{RemoteStatusDetails, RemoteStatusOptions, or_default};
use crate::worktrees::parse_remote_ref;

use super::refusal;
use super::watch::GitProgress;

const OPERATION: &str = "GitVcsDriver.pushCurrentBranch";
const REMOTE_TIMEOUT: Duration = Duration::from_secs(5 * 60);
/// Enough for the refs and settings of a repository with a hundred thousand.
const MANY: usize = 64 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PushedStatus {
    Pushed,
    SkippedUpToDate,
}

/// What `pushCurrentBranch` answers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pushed {
    pub status: PushedStatus,
    pub branch: String,
    pub upstream_branch: Option<String>,
    pub set_upstream: Option<bool>,
    /// Set when the push went to a push remote that the branch does not track.
    pub push_remote: Option<String>,
}

impl Pushed {
    fn up_to_date(branch: &str, upstream: Option<String>, push_remote: Option<String>) -> Self {
        Self {
            status: PushedStatus::SkippedUpToDate,
            branch: branch.to_owned(),
            upstream_branch: upstream,
            set_upstream: None,
            push_remote,
        }
    }

    fn sent(branch: &str, upstream: Option<String>, set_upstream: bool) -> Self {
        Self {
            status: PushedStatus::Pushed,
            branch: branch.to_owned(),
            upstream_branch: upstream,
            set_upstream: Some(set_upstream),
            push_remote: None,
        }
    }
}

/// Where a push of a branch would go (`resolvePushTarget`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PushTarget {
    pub remote_name: String,
    pub branch_name: String,
    /// A push remote that the branch does not track.
    pub via_push_remote: bool,
}

#[derive(Clone, Debug)]
struct Upstream {
    remote: String,
    branch: String,
    full: String,
}

#[derive(Debug)]
struct Destination {
    remote: String,
    branch: String,
    /// False only when `HEAD` goes to the head of its current upstream.
    publishes: bool,
    upstream: Option<Upstream>,
    push_remote: Option<String>,
}

/// An upstream of another name is a base, not where to publish.
fn same_branch(branch: &str, upstream_branch: &str, upstream_ref: &str) -> bool {
    branch == upstream_branch
        || (branch.ends_with(&format!("/{upstream_branch}"))
            && upstream_ref.ends_with(&format!("/{branch}")))
}

/// Without the destination remote's own prefix; `alice/fix` pushed to `origin`
/// keeps its whole name.
pub(crate) fn publish_name(branch: &str, remote: &str) -> String {
    parse_remote_ref(branch, std::slice::from_ref(&remote.to_owned()))
        .map_or_else(|| branch.to_owned(), |found| found.branch)
}

/// The host whose private pull requests have their commits in a repository of
/// their own, `owner/name.private`, beside the public one.
const COMPANIONS: &str = "source.tanstack.com";

fn is_private_companion(url: &str) -> bool {
    let url = url.trim().to_ascii_lowercase();
    let Some((host, path)) = url
        .split_once("://")
        .and_then(|(_, rest)| rest.split_once('/'))
    else {
        return false;
    };
    let host = host.rsplit('@').next().unwrap_or(host);
    let host = host.split(':').next().unwrap_or(host);
    let path = path.trim_end_matches('/');
    host == COMPANIONS
        && path
            .strip_suffix(".git")
            .unwrap_or(path)
            .ends_with(".private")
}

/// What a repository's settings say of its remotes and of who goes where.
#[derive(Default)]
struct Settings<'a> {
    remotes: BTreeSet<&'a str>,
    /// The private ones among them.
    companions: BTreeSet<&'a str>,
    /// By branch.
    followed: HashMap<&'a str, &'a str>,
    pushed: HashMap<&'a str, &'a str>,
}

impl<'a> Settings<'a> {
    /// Reads what `git config -z --get-regexp` lists.
    fn read(listing: &'a str) -> Self {
        let mut settings = Self::default();
        for (key, value) in listing.split('\0').filter_map(|it| it.split_once('\n')) {
            if let Some(remote) = key.strip_prefix("remote.") {
                let remote = remote.strip_suffix(".url").unwrap_or(remote);
                settings.remotes.insert(remote);
                if is_private_companion(value) {
                    settings.companions.insert(remote);
                }
            } else if let Some(branch) = key.strip_prefix("branch.") {
                if let Some(branch) = branch.strip_suffix(".pushremote") {
                    settings.pushed.insert(branch, value);
                } else if let Some(branch) = branch.strip_suffix(".remote") {
                    settings.followed.insert(branch, value);
                }
            }
        }
        settings
    }

    /// The remote that `name`, a ref below `refs/remotes`, is of. One remote's
    /// name can be the beginning of another's, so the longest counts.
    fn remote_of(&self, name: &str) -> Option<&'a str> {
        let mut name = name.strip_prefix("refs/remotes/")?;
        while let Some((remote, _)) = name.rsplit_once('/') {
            if let Some(known) = self.remotes.get(remote) {
                return Some(known);
            }
            name = remote;
        }
        None
    }
}

impl GitDriver {
    /// The remote git itself would push `branch` to, if one is configured.
    pub(crate) async fn configured_push_remote(
        &self,
        cwd: &Path,
        branch: &str,
    ) -> Result<Option<String>> {
        let own = format!("branch.{branch}.pushRemote");
        if let Some(remote) = self.read_config(cwd, &own).await? {
            return Ok(Some(remote));
        }
        self.read_config(cwd, "remote.pushDefault").await
    }

    /// The private repository that `branch` belongs to, unless its settings name
    /// a push remote or it would go there (`target`) anyway: what it follows is
    /// there, or it holds a commit that a branch of that repository has, here or
    /// there, and no other remote. Whatever push defaults say, that is not for a
    /// public remote. Upstream publishes it there.
    async fn private_remote(
        &self,
        cwd: &Path,
        branch: &str,
        tracked: Option<&Upstream>,
        target: Option<&str>,
    ) -> Result<Option<String>> {
        let wanted = r"^(remote\..*\.url|branch\..*\.(remote|pushremote))$";
        let listing = Exec::new(
            "GitVcsDriver.pushCurrentBranch.privateRemotes",
            cwd,
            ["config", "-z", "--get-regexp", wanted],
        )
        .allow_failure()
        .max_output(MANY);
        let listing = self.stdout(listing).await?;
        let settings = Settings::read(&listing);
        if settings.companions.is_empty() || settings.pushed.contains_key(branch) {
            return Ok(None);
        }
        let private = |remote: &str| settings.companions.contains(remote);
        if let Some(tracked) = tracked.filter(|tracked| private(&tracked.remote)) {
            return Ok(Some(tracked.remote.clone()));
        }
        if target.is_none_or(private) {
            return Ok(None);
        }

        let refs = Exec::new(
            "GitVcsDriver.pushCurrentBranch.privateRefs",
            cwd,
            [
                "for-each-ref",
                "--format=%(objectname) %(refname)",
                "refs/heads",
                "refs/remotes",
            ],
        )
        .max_output(MANY);
        let refs = self.stdout(refs).await?;
        let mut ours = None;
        let mut public = BTreeSet::new();
        let mut companions: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
        for (commit, name) in refs.lines().filter_map(|line| line.split_once(' ')) {
            let local = name.strip_prefix("refs/heads/");
            if local == Some(branch) {
                ours = Some(commit);
            }
            let remote = match local {
                Some(local) => { settings.pushed.get(local) }
                    .or_else(|| settings.followed.get(local))
                    .copied()
                    .filter(|remote| private(remote)),
                None => settings.remote_of(name),
            };
            match remote {
                Some(remote) if private(remote) => {
                    companions.entry(remote).or_default().insert(commit);
                }
                Some(_) => {
                    public.insert(commit);
                }
                None => {}
            }
        }
        // A branch without a commit is nothing to push.
        let Some(ours) = ours else {
            return Ok(None);
        };
        let ours = BTreeSet::from([ours]);
        let ours = self.commits_beyond(cwd, &ours, &public).await?;
        let ours: HashSet<&str> = ours.lines().collect();
        if ours.is_empty() {
            return Ok(None);
        }
        for (companion, held) in companions {
            let held = self.commits_beyond(cwd, &held, &public).await?;
            if held.lines().any(|commit| ours.contains(commit)) {
                return Ok(Some(companion.to_owned()));
            }
        }
        Ok(None)
    }

    /// The commits of `from` that `public` does not have, a line each.
    async fn commits_beyond(
        &self,
        cwd: &Path,
        from: &BTreeSet<&str>,
        public: &BTreeSet<&str>,
    ) -> Result<String> {
        let from = from.iter().map(|commit| format!("{commit}\n"));
        let public = public.iter().map(|commit| format!("^{commit}\n"));
        let revisions: String = from.chain(public).collect();
        let listing = Exec::new(
            "GitVcsDriver.pushCurrentBranch.privateCommits",
            cwd,
            [
                "rev-list",
                "--ignore-missing",
                "--max-count=50000",
                "--stdin",
            ],
        )
        .stdin(revisions.as_bytes())
        .max_output(MANY);
        self.stdout(listing).await
    }

    async fn push_remote_of(
        &self,
        cwd: &Path,
        branch: &str,
        fallback: Option<&str>,
    ) -> Result<Option<String>> {
        if let Some(remote) = self.configured_push_remote(cwd, branch).await? {
            return Ok(Some(remote));
        }
        if let Some(fallback) = fallback {
            return Ok(Some(fallback.to_owned()));
        }
        or_default(self.primary_remote_of_any(cwd).await)
    }

    async fn upstream_of_branch(&self, cwd: &Path, branch: &str) -> Result<Option<String>> {
        let found = self.upstream_and_origin_default(cwd, Some(branch)).await;
        or_default(found.map(|(upstream, _)| upstream))
    }

    async fn push_destination(
        &self,
        cwd: &Path,
        branch: &str,
        has_upstream: bool,
    ) -> Result<Option<Destination>> {
        let merge_key = format!("branch.{branch}.merge");
        let remote_key = format!("branch.{branch}.remote");
        if !has_upstream {
            // A deleted upstream keeps its config: publish there again when it
            // was this branch's own, else it was the base, which is kept.
            let mut gone = None;
            let mut gone_base = None;
            let merge = self.read_config(cwd, &merge_key).await?;
            let merge = merge
                .as_deref()
                .and_then(|name| name.strip_prefix("refs/heads/"))
                .filter(|name| !name.is_empty());
            let configured = self.read_config(cwd, &remote_key).await?;
            if let (Some(merge), Some(remote)) = (merge, configured.as_deref())
                && remote != "."
            {
                let full = format!("{remote}/{merge}");
                let upstream = Upstream {
                    remote: remote.to_owned(),
                    branch: merge.to_owned(),
                    full,
                };
                if same_branch(branch, merge, &upstream.full) {
                    gone = Some(upstream);
                } else {
                    gone_base = Some(upstream);
                }
            }
            let fallback = gone.as_ref().map(|gone| gone.remote.as_str());
            let target = self.push_remote_of(cwd, branch, fallback).await?;
            let tracked = gone.as_ref().or(gone_base.as_ref());
            let private = self.private_remote(cwd, branch, tracked, target.as_deref());
            let Some(remote) = private.await?.or(target) else {
                return Ok(None);
            };
            let name = match gone {
                Some(gone) => gone.branch,
                // A local upstream that is gone still gets the whole name.
                None if configured.as_deref() == Some(".") => branch.to_owned(),
                None => publish_name(branch, &remote),
            };
            return Ok(Some(Destination {
                remote,
                branch: name,
                publishes: true,
                upstream: gone_base,
                push_remote: None,
            }));
        }

        if self.read_config(cwd, &remote_key).await?.as_deref() == Some(".") {
            let Some(local) = self.upstream_of_branch(cwd, branch).await? else {
                return Ok(None);
            };
            // A local upstream is a base: publish under the whole local name,
            // so that `origin/main` never lands on the remote's `main`.
            let target = or_default(self.push_remote_of(cwd, branch, None).await)?;
            let private = self.private_remote(cwd, branch, None, target.as_deref());
            let Some(remote) = private.await?.or(target) else {
                return Ok(None);
            };
            return Ok(Some(Destination {
                remote,
                branch: branch.to_owned(),
                publishes: true,
                upstream: Some(Upstream {
                    remote: ".".to_owned(),
                    branch: local.clone(),
                    full: local,
                }),
                push_remote: None,
            }));
        }

        // The named branch's upstream, not `HEAD`'s, which may have moved.
        let Some(full) = self.upstream_of_branch(cwd, branch).await? else {
            return Ok(None);
        };
        let remotes = or_default(self.remotes_longest_first(cwd).await)?;
        let parsed = parse_remote_ref(&full, &remotes)
            .map(|found| (found.remote, found.branch))
            .or_else(|| {
                full.split_once('/')
                    .filter(|(remote, name)| !remote.is_empty() && !name.is_empty())
                    .map(|(remote, name)| (remote.to_owned(), name.to_owned()))
            });
        let Some((remote, name)) = parsed else {
            return Ok(None);
        };
        let upstream = Upstream {
            remote,
            branch: name,
            full,
        };
        if same_branch(branch, &upstream.branch, &upstream.full) {
            // A fork pushes to its push remote and keeps the upstream for pulls,
            // as a plain `git push` does.
            let private = self.private_remote(cwd, branch, Some(&upstream), None);
            let push_remote = match private.await? {
                Some(_) => None,
                None => or_default(self.configured_push_remote(cwd, branch).await)?
                    .filter(|remote| *remote != upstream.remote),
            };
            return Ok(Some(Destination {
                remote: push_remote
                    .clone()
                    .unwrap_or_else(|| upstream.remote.clone()),
                branch: upstream.branch.clone(),
                publishes: false,
                upstream: Some(upstream),
                push_remote,
            }));
        }
        let target = or_default(self.push_remote_of(cwd, branch, None).await)?
            .unwrap_or_else(|| upstream.remote.clone());
        let private = self.private_remote(cwd, branch, Some(&upstream), Some(&target));
        let remote = private.await?.unwrap_or(target);
        Ok(Some(Destination {
            branch: publish_name(branch, &remote),
            remote,
            publishes: true,
            upstream: Some(upstream),
            push_remote: None,
        }))
    }

    pub async fn resolve_push_target(
        &self,
        cwd: &Path,
        branch: &str,
        has_upstream: bool,
    ) -> Result<Option<PushTarget>> {
        let destination = self.push_destination(cwd, branch, has_upstream).await?;
        Ok(destination.map(|destination| PushTarget {
            via_push_remote: destination.push_remote.is_some(),
            remote_name: destination.remote,
            branch_name: destination.branch,
        }))
    }

    async fn remote_contains_head(&self, cwd: &Path, remote_ref: &str, head: &str) -> Result<bool> {
        let full = format!("refs/remotes/{remote_ref}");
        let exec = Exec::new(
            "GitVcsDriver.pushCurrentBranch.publishContainsHead",
            cwd,
            ["merge-base", "--is-ancestor", head, &full],
        )
        .allow_failure();
        or_default(self.run_git(exec).await.map(|ran| ran.exit_code == 0))
    }

    /// The status fetch does not prune, so a tracking ref outlives a branch
    /// deleted elsewhere. Only a remote that answers proves it gone.
    async fn remote_branch_gone(&self, cwd: &Path, remote: &str, branch: &str) -> Result<bool> {
        let full = format!("refs/heads/{branch}");
        let exec = Exec::new(
            "GitVcsDriver.pushCurrentBranch.remoteBranchGone",
            cwd,
            ["ls-remote", "--exit-code", "--heads", "--", remote, &full],
        )
        .stable()
        .timeout(REMOTE_TIMEOUT)
        .allow_failure();
        let gone = self.run_git(exec).await.map(|ran| {
            // The pattern also matches a longer ref that ends with it.
            let suffix = format!("\t{full}");
            ran.exit_code == 2
                || (ran.exit_code == 0
                    && !ran.stdout_truncated
                    && !ran.stdout.split('\n').any(|line| line.ends_with(&suffix)))
        });
        or_default(gone)
    }

    /// Whether a fetched ref is evidence of what the push destination holds: a
    /// fetch reads the first url, a push writes every push url.
    async fn pushes_only_to_fetch_url(&self, cwd: &Path, remote: &str) -> Result<bool> {
        let fetch = Exec::new(
            "GitVcsDriver.pushesOnlyToFetchUrl.fetchUrl",
            cwd,
            ["remote", "get-url", "--", remote],
        );
        let push = Exec::new(
            "GitVcsDriver.pushesOnlyToFetchUrl.pushUrls",
            cwd,
            ["remote", "get-url", "--push", "--all", "--", remote],
        );
        let (fetch, push) = tokio::join!(self.stdout(fetch), self.stdout(push));
        let same = fetch.and_then(|fetch| {
            let push = push?;
            let one_line = fetch
                .strip_suffix('\n')
                .is_some_and(|url| !url.contains('\n'));
            Ok(one_line && push == fetch)
        });
        or_default(same)
    }

    async fn push_remote_has_head(
        &self,
        cwd: &Path,
        remote: &str,
        branch: &str,
        source: &str,
    ) -> Result<bool> {
        if !self.pushes_only_to_fetch_url(cwd, remote).await? {
            return Ok(false);
        }
        // The local ref can be stale when the branch moved elsewhere.
        let spec = format!("+refs/heads/{branch}:refs/remotes/{remote}/{branch}");
        let exec = Exec::new(
            "GitVcsDriver.fetchRemoteTrackingBranch",
            cwd,
            ["fetch", "--quiet", "--no-tags", "--", remote, &spec],
        )
        .stable()
        .timeout(REMOTE_TIMEOUT)
        .allow_failure();
        let fetched = or_default(self.run_git(exec).await.map(|ran| ran.exit_code == 0))?;
        self.invalidate_refs(cwd).await;
        if !fetched {
            return Ok(false);
        }
        self.remote_contains_head(cwd, &format!("{remote}/{branch}"), source)
            .await
    }

    /// Runs a push. Git's own diagnostics name the failure, except that of a
    /// `pre-push` hook, which only the trace can tell.
    async fn run_push(&self, operation: &'static str, cwd: &Path, args: &[&str]) -> Result<()> {
        let mut hook_failure = None;
        let mut sink = |event: GitProgress<'_>| {
            if let GitProgress::HookFinished {
                name: "pre-push",
                exit_code,
                nested: false,
                ..
            } = event
                && exit_code != Some(0)
            {
                let status = exit_code.map_or_else(
                    || "failed".to_owned(),
                    |code| format!("exited with status {code}"),
                );
                hook_failure = Some(format!(
                    "The pre-push hook {status}. Push this branch from a terminal to see its output."
                ));
            }
        };
        let exec = Exec::new(operation, cwd, args)
            .stable()
            .no_timeout()
            .allow_failure();
        let (driver, _launchers) = self.for_push(operation, cwd).await?;
        let ran = driver.run_watched(exec, &mut sink).await;
        self.invalidate_refs(cwd).await;
        let ran = ran?;
        if ran.exit_code == 0 {
            return Ok(());
        }
        let reason = match hook_failure {
            Some(_) => Some(GitFailureReason::PushHookFailed),
            None => classify_git_failure(&ran.stderr),
        };
        let detail = hook_failure.unwrap_or_else(|| failure_detail(reason).to_owned());
        Err(Error::from(GitCommandError {
            reason,
            ..ran.failure(operation, cwd, args.len(), detail)
        }))
    }

    /// `push -u` exits 0 without the upstream when another writer holds the
    /// config lock, so it is written afterwards, with retries.
    async fn record_pushed_upstream(
        &self,
        cwd: &Path,
        branch: &str,
        remote: &str,
        published: &str,
    ) -> Result<bool> {
        let record = async {
            // Without a prior upstream git ignores a merge ref with no remote,
            // so losing the second write leaves none rather than a wrong one.
            let merge = format!("refs/heads/{published}");
            self.write_config(cwd, &format!("branch.{branch}.merge"), &merge)
                .await?;
            self.write_config(cwd, &format!("branch.{branch}.remote"), remote)
                .await?;
            let rebase = self.read_config(cwd, "branch.autoSetupRebase").await?;
            if matches!(rebase.as_deref(), Some("always" | "remote")) {
                self.write_config(cwd, &format!("branch.{branch}.rebase"), "true")
                    .await?;
            }
            Ok::<_, Error>(())
        };
        match record.await {
            Ok(()) => Ok(true),
            Err(error) if error.is_cancelled() => Err(error),
            Err(error) => {
                tracing::warn!(%error, "pushed, but could not record the branch upstream");
                Ok(false)
            }
        }
    }

    /// Publishing retargets the upstream, so what was compared with is kept.
    async fn keep_base(&self, cwd: &Path, branch: &str, upstream: &Upstream) -> Result<()> {
        if self.branch_base_record(cwd, branch).await?.is_some() {
            return Ok(());
        }
        let key = format!("branch.{branch}.t3-merge-base");
        self.write_config(cwd, &key, &upstream.branch).await?;
        let full = format!("branch.{branch}.t3-merge-base-ref");
        if self.read_config(cwd, &full).await?.is_none() {
            let target = if upstream.remote == "." {
                format!("refs/heads/{}", upstream.branch)
            } else {
                format!("refs/remotes/{}", upstream.full)
            };
            self.write_config(cwd, &full, &target).await?;
        }
        Ok(())
    }

    /// Pushes what is checked out to the branch of its name on `remote`,
    /// whatever it tracks, and makes it track that (`pushCurrentBranch` with
    /// a `remoteName`). Never forces.
    pub async fn push_current_branch_to(&self, cwd: &Path, remote: &str) -> Result<Pushed> {
        if let Err(error) = self.refresh_upstream_if_stale(cwd, None, false).await {
            if error.is_cancelled() {
                return Err(error);
            }
            tracing::warn!(%error, "could not refresh the upstream");
        }
        let options = RemoteStatusOptions {
            refresh_upstream: false,
            include_ahead_of_default: false,
            require_divergence: true,
        };
        let details = self.status_details_remote(cwd, options).await?;
        let Some(branch) = details.branch.as_deref() else {
            return Err(Error::from(GitCommandError {
                argument_count: Some(1),
                ..refusal(
                    OPERATION,
                    "git",
                    cwd,
                    "Cannot push from detached HEAD.".to_owned(),
                )
            }));
        };
        let published = publish_name(branch, remote);
        let spec = format!("refs/heads/{branch}:refs/heads/{published}");
        let operation = "GitVcsDriver.pushCurrentBranch.pushWithRequestedRemote";
        self.run_push(operation, cwd, &["push", "--", remote, &spec])
            .await?;
        let recorded = self
            .record_pushed_upstream(cwd, branch, remote, &published)
            .await?;
        let upstream = Some(format!("{remote}/{published}"));
        Ok(Pushed::sent(branch, upstream, recorded))
    }

    /// Pushes what is checked out, publishing the branch when it has no remote
    /// branch of its own. Never forces.
    pub async fn push_current_branch(
        &self,
        cwd: &Path,
        fallback_branch: Option<&str>,
        expected_branch: Option<&str>,
    ) -> Result<Pushed> {
        // Refreshed first, so that the reads below stay close together.
        if let Err(error) = self.refresh_upstream_if_stale(cwd, None, false).await {
            if error.is_cancelled() {
                return Err(error);
            }
            tracing::warn!(%error, "could not refresh the upstream");
        }
        let details = self
            .status_details_remote(
                cwd,
                RemoteStatusOptions {
                    refresh_upstream: false,
                    include_ahead_of_default: false,
                    require_divergence: true,
                },
            )
            .await?;
        let refuse = |detail: String| {
            Error::from(GitCommandError {
                argument_count: Some(1),
                ..refusal(OPERATION, "git", cwd, detail)
            })
        };
        if let Some(expected) = expected_branch
            && details.branch.as_deref() != Some(expected)
        {
            return Err(refuse(format!(
                "{expected} is no longer checked out at {}. Nothing was pushed.",
                cwd.display()
            )));
        }
        let Some(branch) = details.branch.as_deref().or(fallback_branch) else {
            return Err(refuse("Cannot push from detached HEAD.".to_owned()));
        };
        // Pushed by its own ref, so a checkout that changes meanwhile cannot
        // send another branch's commits.
        let source = match &details.branch {
            Some(name) => format!("refs/heads/{name}"),
            None => "HEAD".to_owned(),
        };
        let destination = self
            .push_destination(cwd, branch, details.has_upstream)
            .await?;
        if let Some(skipped) = self
            .nothing_to_push(cwd, branch, &source, &details, destination.as_ref())
            .await?
        {
            return Ok(skipped);
        }

        if destination.is_none()
            && (!details.has_upstream
                || self
                    .read_config(cwd, &format!("branch.{branch}.remote"))
                    .await?
                    .as_deref()
                    == Some("."))
        {
            return Err(refuse(
                "Cannot push because no git remote is configured for this repository.".to_owned(),
            ));
        }

        if let Some(destination) = destination.as_ref().filter(|d| d.publishes) {
            let (remote, published) = (&destination.remote, &destination.branch);
            if let Some(upstream) = &destination.upstream {
                self.keep_base(cwd, branch, upstream).await?;
            }
            let operation = if destination.upstream.is_some() {
                "GitVcsDriver.pushCurrentBranch.pushOwnBranch"
            } else {
                "GitVcsDriver.pushCurrentBranch.pushWithUpstream"
            };
            let spec = format!("{source}:refs/heads/{published}");
            self.run_push(operation, cwd, &["push", "--", remote, &spec])
                .await?;
            let recorded = self
                .record_pushed_upstream(cwd, branch, remote, published)
                .await?;
            let upstream = Some(format!("{remote}/{published}"));
            return Ok(Pushed::sent(branch, upstream, recorded));
        }

        if let Some(destination) = &destination
            && let Some(upstream) = &destination.upstream
        {
            let spec = format!("{source}:refs/heads/{}", destination.branch);
            self.run_push(
                "GitVcsDriver.pushCurrentBranch.pushUpstream",
                cwd,
                &["push", "--", &destination.remote, &spec],
            )
            .await?;
            let name = match destination.push_remote {
                Some(_) => format!("{}/{}", destination.remote, destination.branch),
                None => upstream.full.clone(),
            };
            return Ok(Pushed {
                push_remote: destination.push_remote.clone(),
                ..Pushed::sent(branch, Some(name), false)
            });
        }

        if let Some(expected) = expected_branch {
            // A plain push sends whatever is checked out by now.
            return Err(refuse(format!(
                "Could not resolve where to push {expected}. Nothing was pushed."
            )));
        }
        self.run_push("GitVcsDriver.pushCurrentBranch.push", cwd, &["push"])
            .await?;
        Ok(Pushed::sent(branch, details.upstream_ref, false))
    }

    /// The answer when the destination already has everything.
    async fn nothing_to_push(
        &self,
        cwd: &Path,
        branch: &str,
        source: &str,
        details: &RemoteStatusDetails,
        destination: Option<&Destination>,
    ) -> Result<Option<Pushed>> {
        if details.ahead_count != 0 || details.behind_count != 0 {
            return Ok(None);
        }
        if details.has_upstream {
            if let Some(destination) = destination
                && let Some(push_remote) = &destination.push_remote
            {
                let has = self
                    .push_remote_has_head(cwd, push_remote, &destination.branch, source)
                    .await?;
                return Ok(has.then(|| {
                    let name = format!("{push_remote}/{}", destination.branch);
                    Pushed::up_to_date(branch, Some(name), Some(push_remote.clone()))
                }));
            }
            // A local upstream and a separate push url both leave the publish
            // destination unchecked.
            let up_to_date = match destination {
                None => true,
                Some(destination) => {
                    destination.upstream.as_ref().map(|u| u.remote.as_str()) != Some(".")
                        && self
                            .pushes_only_to_fetch_url(cwd, &destination.remote)
                            .await?
                        // A branch that tracks a base has no remote branch yet.
                        && (destination.publishes
                            || !self
                                .remote_branch_gone(
                                    cwd,
                                    &destination.remote,
                                    &destination.branch,
                                )
                                .await?)
                }
            };
            return Ok(
                up_to_date.then(|| Pushed::up_to_date(branch, details.upstream_ref.clone(), None))
            );
        }
        let base = or_default(self.base_of_branch(cwd, branch, false).await)?;
        if base.is_none() {
            return Ok(None);
        }
        let up_to_date = match destination {
            None => true,
            // The base can contain `HEAD` while the publish branch is behind.
            Some(destination) => {
                let name = format!("{}/{}", destination.remote, destination.branch);
                self.remote_contains_head(cwd, &name, source).await?
                    && self
                        .pushes_only_to_fetch_url(cwd, &destination.remote)
                        .await?
            }
        };
        Ok(up_to_date.then(|| Pushed::up_to_date(branch, None, None)))
    }
}

#[cfg(test)]
mod tests {
    use super::{publish_name, same_branch};

    #[test]
    fn names() {
        assert_eq!(publish_name("origin/odd", "origin"), "odd");
        assert_eq!(publish_name("alice/fix", "origin"), "alice/fix");
        assert!(same_branch("fork/main", "main", "origin/fork/main"));
        assert!(!same_branch("topic", "main", "origin/main"));
    }
}
