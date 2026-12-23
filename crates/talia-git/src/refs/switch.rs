//! Creating and switching branches (`createRef`, `switchRef`).

use std::path::Path;
use std::time::Duration;

use talia_contracts_rpc::{
    GitRefName, VcsCreateRefInput, VcsCreateRefResult, VcsSwitchRefInput, VcsSwitchRefResult,
};

use crate::core::{Exec, classify_git_failure};
use crate::driver::GitDriver;
use crate::error::{Error, GitCommandError, Result};
use crate::text::ascii_trim;

const PROBE_TIMEOUT: Duration = Duration::from_secs(5);
const CHECKOUT: &str = "GitVcsDriver.switchRef.checkout";
const LOCAL_CHANGES: &str =
    "error: Your local changes to the following files would be overwritten by checkout:";

/// Checkout stderr lists the blocking paths, so only this fixed diagnosis
/// replaces the generic message.
fn checkout_detail(stderr: &str) -> &'static str {
    if stderr
        .split('\n')
        .any(|line| line.starts_with(LOCAL_CHANGES))
    {
        "Your local changes would be overwritten by switching branches. Commit, stash, or discard them, then switch again."
    } else {
        "git checkout failed"
    }
}

/// The local branch of `output` (`name TAB upstream`) that tracks `upstream`.
fn tracking_branch<'a>(output: &'a str, upstream: &str) -> Option<&'a str> {
    output.split('\n').find_map(|line| {
        let mut fields = ascii_trim(line).split('\t');
        let (name, found) = (fields.next()?, fields.next()?);
        (!name.is_empty() && found == upstream).then_some(name)
    })
}

/// `<remote>/<branch>` without its first part.
fn without_first_part(name: &str) -> Option<&str> {
    let (remote, branch) = name.split_once('/')?;
    (!remote.is_empty() && !branch.is_empty()).then_some(branch)
}

impl GitDriver {
    async fn switch(&self, cwd: &Path, name: &str) -> Result<Option<String>> {
        let local = format!("refs/heads/{name}");
        let remote = format!("refs/remotes/{name}");
        let (local_exists, remote_exists) = tokio::join!(
            self.show_ref("GitVcsDriver.switchRef.localInputExists", cwd, &local),
            self.show_ref("GitVcsDriver.switchRef.remoteExists", cwd, &remote),
        );
        let (local_exists, remote_exists) = (local_exists?, remote_exists?);
        let only_remote = remote_exists && !local_exists;

        let tracking = if only_remote {
            let exec = Exec::new(
                "GitVcsDriver.switchRef.localTrackingBranch",
                cwd,
                [
                    "for-each-ref",
                    "--format=%(refname:lstrip=2)\t%(upstream)",
                    "refs/heads",
                ],
            )
            .timeout(PROBE_TIMEOUT)
            .allow_failure();
            let ran = self.run_git(exec).await?;
            (ran.exit_code == 0)
                .then(|| tracking_branch(&ran.stdout, &remote).map(str::to_owned))
                .flatten()
        } else {
            None
        };

        // The local branch a remote one would be checked out as.
        let candidate = if only_remote && tracking.is_none() {
            let exec = Exec::new("GitVcsDriver.switchRef.remoteNames", cwd, ["remote"])
                .timeout(PROBE_TIMEOUT)
                .allow_failure();
            let ran = self.run_git(exec).await?;
            let mut names: Vec<String> = Vec::new();
            if ran.exit_code == 0 {
                names.extend(
                    ran.stdout
                        .split('\n')
                        .map(ascii_trim)
                        .filter(|name| !name.is_empty())
                        .map(str::to_owned),
                );
                names.sort_by_key(|name| std::cmp::Reverse(name.encode_utf16().count()));
            }
            crate::worktrees::parse_remote_ref(name, &names)
                .map(|parsed| parsed.branch)
                .or_else(|| without_first_part(name).map(str::to_owned))
        } else {
            None
        };
        let new_tracking = match &candidate {
            Some(branch) => {
                let full = format!("refs/heads/{branch}");
                let exists = self
                    .show_ref(
                        "GitVcsDriver.switchRef.localTrackedBranchTargetExists",
                        cwd,
                        &full,
                    )
                    .await?;
                (!exists).then_some(branch.as_str())
            }
            None => None,
        };

        let checkout: Vec<&str> = match (new_tracking, &tracking, &candidate) {
            _ if local_exists => vec!["checkout", name],
            (Some(branch), ..) => vec!["checkout", branch],
            (None, Some(tracking), _) if remote_exists => vec!["checkout", tracking],
            (None, None, Some(branch)) if remote_exists => {
                vec!["checkout", "--track", "-b", branch, &remote]
            }
            (None, None, None) if remote_exists => vec!["checkout", "--track", name],
            _ => vec!["checkout", name],
        };
        // Older git cannot guard a name with `--end-of-options`; `-` alone is
        // the previous checkout.
        if let Some(&last) = checkout.last()
            && last != "-"
            && last.starts_with('-')
        {
            return Err(GitCommandError::new(
                "GitVcsDriver.switchRef",
                "git",
                cwd,
                "Ref names cannot start with '-'.",
            )
            .into());
        }

        // Before the checkout, so the config lock is not held while files are
        // written. git may have switched even when the checkout fails.
        if let Some(branch) = new_tracking {
            self.create_tracking_branch(cwd, branch, &remote).await?;
        }

        let mut args = checkout.clone();
        args.push("--");
        let count = args.len();
        // Killing a checkout midway leaves a half-updated work tree.
        let mut exec = Exec::new(CHECKOUT, cwd, args)
            .stable()
            .no_timeout()
            .allow_failure();
        // git writes an upstream when it creates a branch, which it also does
        // for a name that only a remote has.
        if checkout.get(1) == Some(&"--track") || (!local_exists && !remote_exists) {
            exec = exec.writes_shared_config();
        }
        let ran = self.run_git(exec).await?;
        if ran.exit_code != 0 {
            let detail = checkout_detail(&ran.stderr);
            return Err(Error::from(GitCommandError {
                reason: classify_git_failure(&ran.stderr),
                ..ran.failure(CHECKOUT, cwd, count, detail)
            }));
        }
        let exec = Exec::new(
            "GitVcsDriver.switchRef.currentBranch",
            cwd,
            ["branch", "--show-current"],
        );
        let current = self.stdout(exec).await?;
        Ok(Some(ascii_trim(&current).to_owned()).filter(|name| !name.is_empty()))
    }

    async fn create_tracking_branch(&self, cwd: &Path, branch: &str, start: &str) -> Result<()> {
        let exec = Exec::new(
            "GitVcsDriver.switchRef.createTrackingBranch",
            cwd,
            ["branch", "--no-track", "--", branch, start],
        )
        .stable()
        .fallback("git branch create failed");
        self.run_git(exec).await?;
        // An untracked branch of this name would make every later switch to the
        // remote detach.
        let upstream = format!("--set-upstream-to={start}");
        let tracked = self
            .retry_config_locked(|| {
                Exec::new(
                    "GitVcsDriver.switchRef.trackRemote",
                    cwd,
                    ["branch", &upstream, "--", branch],
                )
                .stable()
                .writes_shared_config()
            })
            .await;
        if let Err(error) = tracked {
            let full = format!("refs/heads/{branch}");
            let exec = Exec::new(
                "GitVcsDriver.switchRef.removeUntrackedBranch",
                cwd,
                ["update-ref", "-d", &full, start],
            )
            .allow_failure();
            self.run_git(exec).await?;
            return Err(error);
        }
        Ok(())
    }

    /// Checks out a branch, making the local one that tracks a remote one.
    /// `ref_name` of the result is `None` when `HEAD` ended up detached.
    pub async fn switch_ref(&self, input: &VcsSwitchRefInput) -> Result<VcsSwitchRefResult> {
        let cwd = Path::new(input.cwd.as_str());
        let switched = self.switch(cwd, input.ref_name.as_str()).await;
        self.invalidate_refs(cwd).await;
        Ok(VcsSwitchRefResult {
            ref_name: switched?.and_then(|name| GitRefName::new(name).ok()),
        })
    }

    /// `git branch`, then a switch to it when asked.
    pub async fn create_ref(&self, input: &VcsCreateRefInput) -> Result<VcsCreateRefResult> {
        let cwd = Path::new(input.cwd.as_str());
        let name = input.ref_name.as_str();
        let note = self.note_of_start(cwd, "HEAD").await?;
        let exec = Exec::new("GitVcsDriver.createRef", cwd, ["branch", "--", name])
            .timeout(Duration::from_secs(10))
            .fallback("git branch create failed")
            // `branch.autoSetupMerge=always` records an upstream.
            .writes_shared_config();
        let mut created = self.run_git(exec).await.map(|_| ());
        if let (Ok(()), Some(note)) = (&created, note) {
            created = self.keep_note(cwd, name, &note).await;
        }
        if created.is_ok() && input.switch_ref.flatten() == Some(true) {
            created = self.switch(cwd, name).await.map(|_| ());
        }
        self.invalidate_refs(cwd).await;
        created?;
        Ok(VcsCreateRefResult {
            ref_name: input.ref_name.clone(),
        })
    }

    pub async fn list_local_branch_names(&self, cwd: &Path) -> Result<Vec<String>> {
        let exec = Exec::new(
            "GitVcsDriver.listLocalBranchNames",
            cwd,
            [
                "branch",
                "--list",
                "--no-column",
                "--format=%(refname:lstrip=2)",
            ],
        );
        Ok(self
            .stdout(exec)
            .await?
            .split('\n')
            .map(ascii_trim)
            .filter(|name| !name.is_empty())
            .map(str::to_owned)
            .collect())
    }
}
