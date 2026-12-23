//! What the git panel's actions need of the refs (`runFeatureBranchStep`,
//! `shareBranchBase` and `resolvePrBase` of `GitManager.ts`), and what a
//! change request is written from.

use std::path::Path;
use std::time::Duration;

use crate::core::Exec;
use crate::diffs::collapse_binary_format_patches;
use crate::driver::GitDriver;
use crate::error::{Error, Result};
use crate::status::or_default;
use crate::text::ascii_trim;
use crate::worktrees::parse_remote_ref;

impl GitDriver {
    /// The commit `HEAD` names; `None` when it names none, or cannot be read.
    pub async fn commit_of_head(&self, cwd: &Path) -> Result<Option<String>> {
        let args = ["rev-parse", "--verify", "HEAD^{commit}"];
        let exec = Exec::new("GitVcsDriver.resolveCommit", cwd, args);
        match self.stdout(exec).await {
            Ok(printed) => Ok(Some(ascii_trim(&printed).to_owned())),
            Err(Error::Cancelled) => Err(Error::Cancelled),
            Err(_) => Ok(None),
        }
    }

    /// The branch `HEAD` points at, also one without a commit
    /// (`readCurrentBranch`).
    pub async fn head_ref_branch(&self, cwd: &Path) -> Result<Option<String>> {
        let args = ["symbolic-ref", "--quiet", "HEAD"];
        let exec = Exec::new("GitVcsDriver.readCurrentBranch", cwd, args)
            .timeout(Duration::from_secs(5))
            .allow_failure();
        let ran = self.run_git(exec).await?;
        let name = (ran.exit_code == 0)
            .then(|| ascii_trim(&ran.stdout).strip_prefix("refs/heads/"))
            .flatten();
        Ok(name.map(str::to_owned))
    }

    /// `git branch <name> <start>`, without checking it out.
    pub async fn branch_at(&self, cwd: &Path, name: &str, start: &str) -> Result<()> {
        let note = self.note_of_start(cwd, start).await?;
        let args = ["branch", "--", name, start];
        let exec = Exec::new("GitVcsDriver.createRef", cwd, args)
            .timeout(Duration::from_secs(10))
            .fallback("git branch create failed")
            // `branch.autoSetupMerge=always` records an upstream.
            .writes_shared_config();
        let mut made = self.run_git(exec).await.map(drop);
        if let (Ok(()), Some(note)) = (&made, note) {
            made = self.keep_note(cwd, name, &note).await;
        }
        self.invalidate_refs(cwd).await;
        made
    }

    /// Checks out a new branch in a repository without a commit.
    pub async fn checkout_unborn(&self, cwd: &Path, name: &str) -> Result<()> {
        let args = ["checkout", "-b", name, "--"];
        let operation = "GitManager.runFeatureBranchStep.unbornCheckout";
        let exec = Exec::new(operation, cwd, args).no_timeout();
        let made = self.run_git(exec).await;
        self.invalidate_refs(cwd).await;
        made.map(drop)
    }

    /// Records the base of `branch` where `gh pr create` looks for it, when one
    /// is known. A failure to do so is not the push's.
    pub async fn share_branch_base_with_gh(&self, cwd: &Path, branch: &str) {
        let Ok(Some(base)) = self.branch_base_record(cwd, branch).await else {
            return;
        };
        let key = format!("branch.{branch}.gh-merge-base");
        if let Err(error) = self.write_config(cwd, &key, &base).await {
            tracing::warn!(%error, "could not record the branch base for gh");
        }
    }

    /// The branch `name` stands for, local or on a remote
    /// (`resolveBranchName`).
    async fn branch_named(&self, cwd: &Path, name: &str) -> Result<Option<String>> {
        let qualified = if !name.starts_with("refs/") && self.branch_exists(cwd, name).await? {
            format!("refs/heads/{name}")
        } else {
            name.to_owned()
        };
        let args = [
            "rev-parse",
            "--symbolic-full-name",
            "--verify",
            "--end-of-options",
            &qualified,
        ];
        let operation = "GitVcsDriver.resolveBranchName.resolveRef";
        let exec = Exec::new(operation, cwd, args).stable().allow_failure();
        let ran = self.run_git(exec).await?;
        if ran.exit_code != 0 {
            if name == "HEAD" || name == "@" || name.starts_with("refs/") {
                return Ok(None);
            }
            let Some(remote) = or_default(self.primary_remote_of_any(cwd).await)? else {
                return Ok(None);
            };
            let there = self.remote_branch_exists(cwd, &remote, name).await?;
            return Ok(there.then(|| name.to_owned()));
        }
        let full = ascii_trim(&ran.stdout);
        if let Some(local) = full.strip_prefix("refs/heads/") {
            return Ok(Some(local.to_owned()));
        }
        let Some(tracking) = full.strip_prefix("refs/remotes/") else {
            return Ok(None);
        };
        let remotes = self.remotes_longest_first(cwd).await?;
        Ok(parse_remote_ref(tracking, &remotes).map(|found| found.branch))
    }

    /// The base of a change request of `branch` as the repository's own records
    /// give it: what was noted for the branch, then what it tracks
    /// (`resolvePrBase` up to the point where it asks the host). `remote` is
    /// where `branch` is published, and `upstream_ref` is not given when that is
    /// another repository.
    pub async fn recorded_change_request_base(
        &self,
        cwd: &Path,
        branch: &str,
        upstream_ref: Option<&str>,
        remote: Option<&str>,
    ) -> Result<Option<ChangeRequestBase>> {
        let key = format!("branch.{branch}.t3-merge-base-ref");
        if let Some(recorded) = self.read_config(cwd, &key).await?
            && (recorded.starts_with("refs/heads/") || recorded.starts_with("refs/remotes/"))
            && let Some(base) = self.branch_named(cwd, &recorded).await?
        {
            return Ok(Some(ChangeRequestBase::new(base, recorded)));
        }
        if let Some(configured) = self.branch_base_record(cwd, branch).await? {
            let full = configured.starts_with("refs/");
            let local = if full {
                configured.clone()
            } else {
                format!("refs/heads/{configured}")
            };
            if let Some(base) = self.branch_named(cwd, &local).await? {
                // A local branch with the name of a remote one must not be
                // read as that one.
                let shadows = configured.contains('/')
                    && !full
                    && self
                        .branch_named(cwd, &format!("refs/remotes/{configured}"))
                        .await?
                        .is_some();
                let revision = if full || shadows { local } else { base.clone() };
                return Ok(Some(ChangeRequestBase::new(base, revision)));
            }
            if configured.contains('/') && !full {
                let tracking = format!("refs/remotes/{configured}");
                if let Some(base) = self.branch_named(cwd, &tracking).await? {
                    return Ok(Some(ChangeRequestBase::new(base, tracking)));
                }
            }
            if let Some(base) = self.branch_named(cwd, &configured).await? {
                return Ok(Some(ChangeRequestBase::new(base.clone(), base)));
            }
        }
        if let Some(upstream) = upstream_ref {
            let upstream = ascii_trim(upstream);
            let upstream = upstream.strip_prefix("refs/remotes/").unwrap_or(upstream);
            let name = remote
                .and_then(|remote| {
                    parse_remote_ref(upstream, std::slice::from_ref(&remote.to_owned()))
                })
                .map(|found| found.branch)
                .unwrap_or_else(|| {
                    let after = upstream.split_once('/').map(|(_, after)| after);
                    after.unwrap_or(upstream).to_owned()
                });
            if !name.is_empty() && name != branch {
                return Ok(Some(ChangeRequestBase::new(name.clone(), name)));
            }
        }
        Ok(None)
    }

    /// The base when neither the repository's records nor the host name one:
    /// the default branch of the primary remote, else `main`.
    pub async fn default_change_request_base(&self, cwd: &Path) -> Result<String> {
        if let Some(primary) = or_default(self.primary_remote_of_any(cwd).await)?
            && let Some(default) = or_default(self.default_branch_of(cwd, &primary, None).await)?
        {
            return Ok(default);
        }
        Ok("main".to_owned())
    }

    /// What the remote itself says about the branch `remote_branch` there, set
    /// against the local `branch` (`verifyPublishedPrHead`). `None` when it
    /// gives no usable answer.
    pub async fn published_head_of(
        &self,
        cwd: &Path,
        branch: &str,
        remote: &str,
        remote_branch: &str,
    ) -> Result<Option<Published>> {
        let commit = format!("refs/heads/{branch}^{{commit}}");
        let args = ["rev-parse", "--verify", &commit];
        let exec = Exec::new("GitVcsDriver.resolveCommit", cwd, args);
        let local = ascii_trim(&self.stdout(exec).await?).to_owned();
        let wanted = format!("refs/heads/{remote_branch}");
        let args = [
            "ls-remote",
            "--refs",
            "--exit-code",
            "--",
            remote,
            wanted.as_str(),
        ];
        let exec = Exec::new("GitManager.verifyPublishedPrHead", cwd, args)
            .timeout(Duration::from_secs(20))
            .allow_failure();
        let ran = self.run_git(exec).await?;
        if ran.stdout_truncated || !matches!(ran.exit_code, 0 | 2) {
            return Ok(None);
        }
        // Git also lists refs that only end in the name.
        let there = ran.stdout.split('\n').find_map(|line| {
            let (commit, name) = line.split_once('\t')?;
            (name == wanted).then_some(commit)
        });
        Ok(Some(match there {
            Some(there) if there == local => Published::Current,
            Some(_) => Published::Other,
            None => Published::Missing,
        }))
    }

    /// The revision the commits of a change request into `base` are read
    /// against: the remote's last known tip of it (`resolveBaseRangeRef`).
    pub async fn change_request_range_base(&self, cwd: &Path, base: &str) -> Result<String> {
        if base.starts_with("refs/") {
            return Ok(base.to_owned());
        }
        let Some(remote) = or_default(self.primary_remote_of_any(cwd).await)? else {
            return Ok(base.to_owned());
        };
        Ok(
            match self
                .resolve_remote_tracking_commit(cwd, base, &remote)
                .await
            {
                Ok(found) => found.commit_sha,
                Err(error) if error.is_cancelled() => return Err(error),
                Err(_) => base.to_owned(),
            },
        )
    }

    /// The commits and changes of `HEAD` since `base` (`readRangeContext`).
    pub async fn range_context(&self, cwd: &Path, base: &str) -> Result<RangeContext> {
        let commits = format!("{base}..HEAD");
        let changes = format!("{base}...HEAD");
        let log = [
            "log",
            "--oneline",
            "--no-color",
            "--no-decorate",
            "--no-show-signature",
            "--encoding=UTF-8",
            "--end-of-options",
            &commits,
        ];
        let stat = [
            "-c",
            "diff.relative=false",
            "diff",
            "--stat",
            "--no-color",
            "--end-of-options",
            &changes,
        ];
        let patch = [
            "-c",
            "diff.relative=false",
            "diff",
            "--no-color",
            "--no-ext-diff",
            "--no-textconv",
            "--patch",
            "--minimal",
            "--end-of-options",
            &changes,
        ];
        let read = |operation: &'static str, args: &[&str], most: usize| {
            Exec::new(operation, cwd, args).max_output(most).truncate()
        };
        let log = read("GitVcsDriver.readRangeContext.log", &log, 19_000);
        let stat = read("GitVcsDriver.readRangeContext.diffStat", &stat, 19_000);
        let patch = read("GitVcsDriver.readRangeContext.diffPatch", &patch, 59_000);
        let (commits, summary, patch) =
            tokio::try_join!(self.stdout(log), self.stdout(stat), self.stdout(patch))?;
        Ok(RangeContext {
            commit_summary: commits,
            diff_summary: summary,
            diff_patch: collapse_binary_format_patches(&patch),
        })
    }
}

/// A branch as a remote has it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Published {
    /// With the local branch's commit.
    Current,
    /// With another commit.
    Other,
    Missing,
}

/// The branch a change request would be merged into, and what its commits are
/// compared with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChangeRequestBase {
    pub branch: String,
    pub revision: String,
}

impl ChangeRequestBase {
    fn new(branch: String, revision: String) -> Self {
        Self { branch, revision }
    }
}

/// What a change request would hold.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RangeContext {
    pub commit_summary: String,
    pub diff_summary: String,
    pub diff_patch: String,
}
