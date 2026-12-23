//! The branch against its upstream and the default branch, as
//! `readStatusDetailsRemote` reads it.

use std::path::Path;

use serde::Serialize;

use super::{command_error, is_missing_folder, is_unborn_head, or_default, parse};
use crate::core::{Exec, is_non_repository};
use crate::driver::GitDriver;
use crate::error::Result;
use crate::text::ascii_trim;

#[derive(Clone, Copy, Debug)]
pub struct RemoteStatusOptions {
    /// Fetch the upstream when it is due. Off when the automatic fetch
    /// interval is zero.
    pub refresh_upstream: bool,
    pub include_ahead_of_default: bool,
    /// Fail when the branch cannot be compared with its upstream.
    pub require_divergence: bool,
}

impl Default for RemoteStatusOptions {
    fn default() -> Self {
        Self {
            refresh_upstream: true,
            include_ahead_of_default: true,
            require_divergence: false,
        }
    }
}

/// Upstream `GitRemoteStatusDetails`.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteStatusDetails {
    pub is_repo: bool,
    pub has_primary_remote: bool,
    pub default_branch: Option<String>,
    pub is_default_branch: bool,
    pub branch: Option<String>,
    pub upstream_ref: Option<String>,
    pub has_upstream: bool,
    pub ahead_count: u64,
    pub behind_count: u64,
    pub ahead_of_default_count: u64,
}

impl RemoteStatusDetails {
    fn not_a_repository() -> Self {
        Self {
            is_repo: false,
            has_primary_remote: false,
            default_branch: None,
            is_default_branch: false,
            branch: None,
            upstream_ref: None,
            has_upstream: false,
            ahead_count: 0,
            behind_count: 0,
            ahead_of_default_count: 0,
        }
    }
}

/// A base a branch is compared with: what to call it, and the full ref.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ComparisonBase {
    pub base_ref: String,
    pub comparison_ref: String,
}

impl ComparisonBase {
    fn new(base_ref: impl Into<String>, comparison_ref: impl Into<String>) -> Self {
        Self {
            base_ref: base_ref.into(),
            comparison_ref: comparison_ref.into(),
        }
    }
}

const BASE_CANDIDATES: [&str; 2] = ["main", "master"];

/// The branch a `refs/remotes/<remote>/HEAD` line points at.
fn default_of_remote_head(value: &str, remote: &str) -> Option<String> {
    ascii_trim(value)
        .strip_prefix("refs/remotes/")?
        .strip_prefix(remote)?
        .strip_prefix('/')
        .filter(|name| !name.is_empty() && *name != "HEAD")
        .map(str::to_owned)
}

fn upstream_of(line: &str, spec: &str) -> Option<String> {
    let line = ascii_trim(line);
    let short = line
        .strip_prefix("refs/remotes/")
        .or_else(|| line.strip_prefix("refs/heads/"))
        .unwrap_or(line);
    (!short.is_empty() && short != spec).then(|| short.to_owned())
}

impl GitDriver {
    /// The default branch `remote` had when last fetched.
    /// The branch the remote's `HEAD` points at (`resolveDefaultBranchName`).
    pub async fn resolve_default_branch_name(
        &self,
        cwd: &Path,
        remote: &str,
    ) -> Result<Option<String>> {
        self.default_branch_of(cwd, remote, None).await
    }

    pub(crate) async fn default_branch_of(
        &self,
        cwd: &Path,
        remote: &str,
        git_dir: Option<&Path>,
    ) -> Result<Option<String>> {
        let head = format!("refs/remotes/{remote}/HEAD");
        let mut args = git_dir_args(git_dir);
        // Unlike `symbolic-ref`, this fails when the remote deleted the branch.
        args.extend(
            [
                "rev-parse",
                "--verify",
                "--quiet",
                "--symbolic-full-name",
                &head,
            ]
            .map(Into::into),
        );
        let exec = Exec::new("GitVcsDriver.resolveDefaultBranchName", cwd, args).allow_failure();
        let ran = self.run_git(exec).await?;
        Ok((ran.exit_code == 0)
            .then(|| default_of_remote_head(&ran.stdout, remote))
            .flatten())
    }

    /// `origin`'s default branch, or the first remote's when there is no
    /// `origin`. `known_origin` saves asking again.
    pub(crate) async fn primary_default_branch(
        &self,
        cwd: &Path,
        git_dir: Option<&Path>,
        known_origin: Option<Option<String>>,
    ) -> Result<Option<String>> {
        let origin = match known_origin {
            Some(known) => known,
            None => self.default_branch_of(cwd, "origin", git_dir).await?,
        };
        if origin.is_some() {
            return Ok(origin);
        }
        let mut args = git_dir_args(git_dir);
        args.push("remote".into());
        let listed = self
            .stdout(Exec::new("GitVcsDriver.listRemoteNames", cwd, args))
            .await?;
        let names: Vec<&str> = listed
            .split('\n')
            .map(ascii_trim)
            .filter(|name| !name.is_empty())
            .collect();
        match names.first() {
            Some(first) if !names.contains(&"origin") => {
                self.default_branch_of(cwd, first, git_dir).await
            }
            _ => Ok(None),
        }
    }

    pub(crate) async fn remote_branch_exists(
        &self,
        cwd: &Path,
        remote: &str,
        name: &str,
    ) -> Result<bool> {
        let full = format!("refs/remotes/{remote}/{name}");
        let exec = Exec::new(
            "GitVcsDriver.remoteBranchExists",
            cwd,
            ["show-ref", "--verify", "--quiet", &full],
        )
        .allow_failure();
        Ok(self.run_git(exec).await?.exit_code == 0)
    }

    pub(crate) async fn comparison_base(
        &self,
        cwd: &Path,
        base: &str,
    ) -> Result<Option<ComparisonBase>> {
        let full = if base.starts_with("refs/heads/") || base.starts_with("refs/remotes/") {
            base.to_owned()
        } else if base.contains('/') && !base.starts_with("refs/") {
            format!("refs/remotes/{base}")
        } else {
            return Ok(None);
        };
        let exec = Exec::new(
            "GitVcsDriver.resolveComparisonBaseRef",
            cwd,
            ["show-ref", "--verify", "--quiet", &full],
        )
        .allow_failure();
        Ok((self.run_git(exec).await?.exit_code == 0).then(|| ComparisonBase::new(base, full)))
    }

    /// The remote branch `name` tracks. It may be on another remote than the
    /// primary one.
    async fn tracked_remote_base(&self, cwd: &Path, name: &str) -> Result<Option<ComparisonBase>> {
        let spec = format!("{name}@{{upstream}}");
        let exec = Exec::new(
            "GitVcsDriver.resolveTrackedRemoteBaseRef",
            cwd,
            ["rev-parse", "--symbolic-full-name", &spec],
        )
        .allow_failure();
        let ran = self.run_git(exec).await?;
        let full = ascii_trim(&ran.stdout);
        Ok(full
            .strip_prefix("refs/remotes/")
            .filter(|_| ran.exit_code == 0)
            .map(|short| ComparisonBase::new(short, full)))
    }

    /// Where the branch `name` was cut from, as recorded or as best guessed,
    /// for a branch with no upstream of its own.
    pub(crate) async fn base_of_branch(
        &self,
        cwd: &Path,
        name: &str,
        allow_remote_of_current: bool,
    ) -> Result<Option<ComparisonBase>> {
        let key = format!("branch.{name}.t3-merge-base-ref");
        let recorded = self.read_config(cwd, &key).await?;
        if let Some(recorded) = recorded
            .as_deref()
            .filter(|r| r.starts_with("refs/heads/") || r.starts_with("refs/remotes/"))
            && let Some(base) = self.comparison_base(cwd, recorded).await?
        {
            let short = recorded.strip_prefix("refs/remotes/").unwrap_or(recorded);
            let base_ref = if self.branch_exists(cwd, short).await? {
                recorded
            } else {
                short
            };
            return Ok(Some(ComparisonBase::new(base_ref, base.comparison_ref)));
        }

        let configured = self
            .branch_base_record(cwd, name)
            .await?
            .unwrap_or_default();
        let configured_base = self.comparison_base(cwd, &configured).await?;
        if configured_base.is_some()
            && configured.contains('/')
            && !configured.starts_with("refs/")
            && self.branch_exists(cwd, &configured).await?
        {
            let full = format!("refs/heads/{configured}");
            return Ok(Some(ComparisonBase::new(full.clone(), full)));
        }
        if configured_base.is_some() {
            return Ok(configured_base);
        }
        if !configured.is_empty()
            && configured != name
            && let Some(tracked) = self.tracked_remote_base(cwd, &configured).await?
        {
            return Ok(Some(tracked));
        }

        let primary = or_default(self.primary_remote_of_any(cwd).await)?;
        let default = match &primary {
            Some(remote) => self.default_branch_of(cwd, remote, None).await?,
            None => None,
        };
        let candidates = [Some(configured), default]
            .into_iter()
            .flatten()
            .chain(BASE_CANDIDATES.map(str::to_owned));
        let prefix = primary
            .as_deref()
            .filter(|remote| *remote != "origin")
            .map(|remote| format!("{remote}/"));
        for candidate in candidates {
            if candidate.is_empty() {
                continue;
            }
            let short = candidate
                .strip_prefix("origin/")
                .or_else(|| candidate.strip_prefix(prefix.as_deref()?))
                .unwrap_or(&candidate);
            if short.is_empty() {
                continue;
            }
            if short == name {
                if !allow_remote_of_current {
                    continue;
                }
                if let Some(tracked) = self.tracked_remote_base(cwd, name).await? {
                    return Ok(Some(tracked));
                }
                if let Some(remote) = &primary
                    && self.remote_branch_exists(cwd, remote, short).await?
                {
                    return Ok(Some(ComparisonBase::new(
                        format!("{remote}/{short}"),
                        format!("refs/remotes/{remote}/{short}"),
                    )));
                }
                continue;
            }
            if let Some(remote) = &primary
                && self.remote_branch_exists(cwd, remote, short).await?
            {
                return Ok(Some(ComparisonBase::new(
                    format!("{remote}/{short}"),
                    format!("refs/remotes/{remote}/{short}"),
                )));
            }
            if self.branch_exists(cwd, short).await? {
                return Ok(Some(ComparisonBase::new(
                    short,
                    format!("refs/heads/{short}"),
                )));
            }
        }
        Ok(None)
    }

    /// The base recorded for a branch, under this key or the one before it.
    pub(crate) async fn branch_base_record(
        &self,
        cwd: &Path,
        name: &str,
    ) -> Result<Option<String>> {
        let key = format!("branch.{name}.t3-merge-base");
        if let Some(base) = self.read_config(cwd, &key).await? {
            return Ok(Some(base));
        }
        let legacy = format!("branch.{name}.gh-merge-base");
        self.read_config(cwd, &legacy).await
    }

    pub(crate) async fn primary_remote_of_any(&self, cwd: &Path) -> Result<Option<String>> {
        if !self.has_any_remote(cwd).await? {
            return Ok(None);
        }
        self.primary_remote(cwd).await
    }

    /// The commits of `head` that the base of branch `name` does not have.
    pub(super) async fn ahead_of_base(&self, cwd: &Path, name: &str, head: &str) -> Result<u64> {
        let Some(base) = self.base_of_branch(cwd, name, false).await? else {
            return Ok(0);
        };
        let range = format!("{}..{head}", base.comparison_ref);
        let exec = Exec::new(
            "GitVcsDriver.computeAheadCountAgainstBase",
            cwd,
            ["rev-list", "--count", "--end-of-options", &range],
        )
        .allow_failure();
        let ran = self.run_git(exec).await?;
        if ran.exit_code != 0 {
            return Ok(0);
        }
        Ok(talia_prims::js::trim(&ran.stdout).parse().unwrap_or(0))
    }

    /// The upstream of `branch` (or of `HEAD`), and what `origin/HEAD` says,
    /// which is only known once the upstream resolved.
    pub(crate) async fn upstream_and_origin_default(
        &self,
        cwd: &Path,
        branch: Option<&str>,
    ) -> Result<(Option<String>, Option<Option<String>>)> {
        let spec = format!("{}@{{upstream}}", branch.unwrap_or_default());
        let exec = Exec::new(
            "GitVcsDriver.resolveCurrentUpstream",
            cwd,
            [
                "rev-parse",
                "--symbolic-full-name",
                &spec,
                "refs/remotes/origin/HEAD",
            ],
        )
        .allow_failure();
        let ran = self.run_git(exec).await?;
        let mut lines = ran.stdout.split('\n');
        let upstream = upstream_of(lines.next().unwrap_or_default(), &spec);
        let origin = upstream.is_some().then(|| {
            (ran.exit_code == 0)
                .then(|| default_of_remote_head(lines.next().unwrap_or_default(), "origin"))
                .flatten()
        });
        Ok((upstream, origin))
    }

    pub async fn status_details_remote(
        &self,
        cwd: &Path,
        options: RemoteStatusOptions,
    ) -> Result<RemoteStatusDetails> {
        self.read_status_details_remote(cwd, options, false).await
    }

    /// [`Self::status_details_remote`] after the whole fetch, not only the few
    /// seconds a status waits (`AwaitStatusFetch`): for who acts on the answer
    /// and asks only once.
    pub async fn status_details_remote_fetched(
        &self,
        cwd: &Path,
        options: RemoteStatusOptions,
    ) -> Result<RemoteStatusDetails> {
        self.read_status_details_remote(cwd, options, true).await
    }

    async fn read_status_details_remote(
        &self,
        cwd: &Path,
        options: RemoteStatusOptions,
        wait_for_fetch: bool,
    ) -> Result<RemoteStatusDetails> {
        const OPERATION: &str = "GitVcsDriver.statusDetailsRemote.branch";
        let exec = Exec::new(
            OPERATION,
            cwd,
            ["rev-parse", "--symbolic-full-name", "HEAD"],
        )
        .stable()
        .allow_failure();
        let ran = match self.run_git(exec).await {
            Err(error) if !error.is_cancelled() && is_missing_folder(cwd).await => {
                return Ok(RemoteStatusDetails::not_a_repository());
            }
            ran => ran?,
        };
        let (branch, head_ref) = if ran.exit_code == 0 {
            (
                parse::branch_of_head_ref(&ran.stdout),
                ascii_trim(&ran.stdout).to_owned(),
            )
        } else if is_non_repository(&ran.stderr) {
            return Ok(RemoteStatusDetails::not_a_repository());
        } else if !is_unborn_head(&ran.stderr) {
            return Err(command_error(
                OPERATION,
                cwd,
                3,
                &ran,
                "Git branch lookup failed.",
            ));
        } else {
            let exec = Exec::new(
                "GitVcsDriver.statusDetailsRemote.unbornBranch",
                cwd,
                ["symbolic-ref", "--quiet", "HEAD"],
            );
            // An unborn branch has no ref to ask for its upstream.
            (
                parse::branch_of_head_ref(&self.stdout(exec).await?),
                String::new(),
            )
        };

        let mut upstream_remote = None;
        if options.refresh_upstream {
            // A detached `HEAD` prints `HEAD`, which has no upstream.
            let known = if head_ref.starts_with("refs/") {
                head_ref.as_str()
            } else {
                ""
            };
            match self
                .refresh_upstream_if_stale(cwd, Some(known), wait_for_fetch)
                .await
            {
                Err(error) if error.is_cancelled() => return Err(error),
                Err(error) if !is_missing_folder(cwd).await => {
                    tracing::warn!(%error, "could not refresh the upstream");
                }
                Err(_) => {}
                Ok(remote) => upstream_remote = remote,
            }
        }
        // The branch read above is named, so a checkout that moves meanwhile
        // cannot swap in another branch's upstream or counts.
        let status_branch = branch
            .as_deref()
            .filter(|_| head_ref.starts_with("refs/heads/"));
        let (mut upstream, origin_default) = if upstream_remote.as_deref() == Some("") {
            (None, None)
        } else {
            self.upstream_and_origin_default(cwd, status_branch).await?
        };
        // Trimming a remote that starts with Unicode space can leave a slash.
        if let Some(found) = upstream.as_deref()
            && found.starts_with('/')
        {
            upstream = self.remote_of_upstream(cwd, found).await?;
        }

        let mut ahead = 0;
        let mut behind = 0;
        if let Some(upstream_ref) = &upstream {
            let range = status_branch.map_or_else(
                || "HEAD...@{upstream}".to_owned(),
                |name| format!("{head_ref}...{name}@{{upstream}}"),
            );
            let exec = Exec::new(
                "GitVcsDriver.statusDetailsRemote.divergence",
                cwd,
                ["rev-list", "--left-right", "--count", &range],
            )
            .allow_failure();
            let ran = self.run_git(exec).await?;
            if ran.exit_code == 0 {
                let mut counts = ran.stdout.split_whitespace();
                let mut next = || counts.next().and_then(|n| n.parse().ok()).unwrap_or(0);
                ahead = next();
                behind = next();
            } else if options.require_divergence {
                return Err(command_error(
                    "GitVcsDriver.statusDetailsRemote.divergence",
                    cwd,
                    3,
                    &ran,
                    format!(
                        "Could not compare {} with {upstream_ref}.",
                        branch.as_deref().unwrap_or("HEAD")
                    ),
                ));
            }
        } else if let Some(name) = &branch
            && (options.include_ahead_of_default || options.require_divergence)
        {
            // Without an upstream this still says whether there is anything
            // to push.
            let head = status_branch.map_or("HEAD", |_| head_ref.as_str());
            ahead = or_default(self.ahead_of_base(cwd, name, head).await)?;
        }

        let has_primary_remote = self.has_any_remote(cwd).await?;
        let default_branch = if has_primary_remote {
            self.primary_default_branch(cwd, None, origin_default)
                .await?
        } else {
            None
        };
        let is_default = branch.as_deref().is_some_and(|name| {
            default_branch.as_deref().map_or_else(
                || name == "main" || name == "master",
                |default| name == default,
            )
        });
        let ahead_of_default = match &branch {
            Some(name) if !is_default && options.include_ahead_of_default => {
                if upstream.is_none() {
                    ahead
                } else {
                    or_default(self.ahead_of_base(cwd, name, "HEAD").await)?
                }
            }
            _ => 0,
        };

        Ok(RemoteStatusDetails {
            is_repo: true,
            has_primary_remote,
            default_branch,
            is_default_branch: is_default,
            branch,
            has_upstream: upstream.is_some(),
            upstream_ref: upstream,
            ahead_count: ahead,
            behind_count: behind,
            ahead_of_default_count: ahead_of_default,
        })
    }

    /// `upstream` if it names a branch of a remote.
    async fn remote_of_upstream(&self, cwd: &Path, upstream: &str) -> Result<Option<String>> {
        let remotes = or_default(self.remotes_longest_first(cwd).await)?;
        let named = crate::worktrees::parse_remote_ref(upstream, &remotes).is_some();
        let split = upstream
            .split_once('/')
            .is_some_and(|(remote, branch)| !remote.is_empty() && !branch.is_empty());
        Ok((named || split).then(|| upstream.to_owned()))
    }
}

pub(super) fn git_dir_args(git_dir: Option<&Path>) -> Vec<std::ffi::OsString> {
    git_dir.map_or_else(Vec::new, |dir| vec!["--git-dir".into(), dir.into()])
}
