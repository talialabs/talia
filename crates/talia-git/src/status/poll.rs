//! Reads for whoever follows a folder: what a poll of its branch found, where
//! its `HEAD` is, and the remote its branch belongs to.

use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use super::{METADATA_MAX_OUTPUT_BYTES, RemoteStatusDetails, RemoteStatusOptions, or_default};
use crate::core::Exec;
use crate::driver::GitDriver;
use crate::error::Result;
use crate::text::ascii_trim;

/// What [`GitDriver::status_poll`] found.
#[derive(Clone, Debug, PartialEq)]
pub struct StatusPoll {
    pub details: RemoteStatusDetails,
    /// Changes when a ref, `HEAD` or the configuration did, and with them
    /// maybe the base of the branch. Upstream's stamp (`readStatusInputs`)
    /// leaves out refs that cannot matter, so this one changes more often.
    pub input_stamp: Option<String>,
    /// [`GitDriver::refs_generation`] of the repository.
    pub refs_generation: u64,
}

/// The URL git fetches from: the first, after the last empty one where that
/// clears those before it.
fn fetch_url(urls: &[&str], empty_resets: bool) -> Option<String> {
    let start = if empty_resets {
        urls.iter()
            .rposition(|url| url.is_empty())
            .map_or(0, |i| i + 1)
    } else {
        0
    };
    let line = urls.get(start)?.split('\n').next()?;
    let url = talia_prims::js::trim(line);
    (!url.is_empty()).then(|| url.to_owned())
}

impl GitDriver {
    /// The branch against its upstream and base, after fetching the upstream
    /// when it is due (`readStatusPoll`). `None` when any of it cannot be read.
    pub async fn status_poll(
        &self,
        cwd: &Path,
        refresh_upstream: bool,
    ) -> Result<Option<StatusPoll>> {
        let options = RemoteStatusOptions {
            refresh_upstream,
            ..RemoteStatusOptions::default()
        };
        let details = match self.status_details_remote(cwd, options).await {
            Ok(details) if details.is_repo => details,
            Err(error) if error.is_cancelled() => return Err(error),
            _ => return Ok(None),
        };
        let Some(common) = or_default(self.common_dir(cwd).await)? else {
            return Ok(None);
        };
        // Before the stamp: a ref that moves in between changes the next one.
        let refs_generation = self.refs_generation(&common);
        Ok(Some(StatusPoll {
            details,
            input_stamp: self.status_input_stamp(cwd).await?,
            refs_generation,
        }))
    }

    /// The stamp of [`StatusPoll`] as it is now.
    pub async fn status_input_stamp(&self, cwd: &Path) -> Result<Option<String>> {
        let Some(refs) = self.picker_refs(cwd).await? else {
            return Ok(None);
        };
        let exec = Exec::new(
            "GitVcsDriver.readStatusInputs.config",
            cwd,
            ["config", "--includes", "--null", "--list"],
        )
        .max_output(METADATA_MAX_OUTPUT_BYTES)
        .allow_failure();
        let Some(config) = or_default(self.run_git(exec).await.map(Some))? else {
            return Ok(None);
        };
        if config.exit_code != 0 {
            return Ok(None);
        }
        let mut hash = Sha256::new();
        hash.update(refs.as_bytes());
        hash.update([0]);
        hash.update(config.stdout.as_bytes());
        let digest = hash.finalize();
        Ok(Some(digest.iter().map(|b| format!("{b:02x}")).collect()))
    }

    /// The file `HEAD` of the checkout, or `None` without a repository.
    pub async fn head_path(&self, cwd: &Path) -> Result<Option<PathBuf>> {
        // Clients go on following threads whose worktree was removed.
        if matches!(tokio::fs::try_exists(cwd).await, Ok(false)) {
            return Ok(None);
        }
        let exec = Exec::new(
            "GitWorkflowService.headPath",
            cwd,
            ["rev-parse", "--path-format=absolute", "--git-path", "HEAD"],
        )
        .allow_failure();
        let ran = or_default(self.run_git(exec).await.map(Some))?;
        Ok(ran
            .filter(|ran| ran.exit_code == 0)
            .map(|ran| talia_prims::js::trim(&ran.stdout).to_owned())
            .filter(|path| !path.is_empty())
            .map(PathBuf::from))
    }

    /// The fetch URL of the remote `branch` belongs to, or of `origin`
    /// (`resolveHostingProviderForLocalStatus`).
    pub async fn hosting_remote_url(
        &self,
        cwd: &Path,
        branch: Option<&str>,
    ) -> Result<Option<String>> {
        let exec = Exec::new(
            "GitManager.readHostingConfig",
            cwd,
            [
                "config",
                "-z",
                "--get-regexp",
                "^(branch\\..*\\.remote|remote\\..*\\.url)$",
            ],
        )
        .allow_failure();
        let Some(ran) = or_default(self.run_git(exec).await.map(Some))? else {
            return Ok(None);
        };
        let entries: Vec<(&str, &str)> = ran
            .stdout
            .split_terminator('\0')
            .map(|entry| entry.split_once('\n').unwrap_or((entry, "")))
            .collect();
        let branch_key = branch.map(|branch| format!("branch.{branch}.remote"));
        let remote = branch_key
            .and_then(|key| entries.iter().rfind(|(name, _)| *name == key))
            .map(|(_, value)| ascii_trim(value))
            .filter(|remote| !remote.is_empty())
            .unwrap_or("origin");
        for name in [remote, "origin"] {
            let key = format!("remote.{name}.url");
            let urls: Vec<&str> = entries
                .iter()
                .filter(|(name, _)| *name == key)
                .map(|(_, value)| *value)
                .collect();
            let resets = urls.contains(&"") && self.git_at_least(cwd, 46).await?;
            if let Some(url) = fetch_url(&urls, resets) {
                return Ok(Some(url));
            }
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::fetch_url;

    #[test]
    fn an_empty_url_clears_the_ones_before_it() {
        assert_eq!(fetch_url(&["a", "", "b"], true).as_deref(), Some("b"));
        assert_eq!(fetch_url(&["a", "", "b"], false).as_deref(), Some("a"));
        assert_eq!(fetch_url(&["", "b"], false), None);
        assert_eq!(fetch_url(&["a", ""], true), None);
        assert_eq!(fetch_url(&[], true), None);
    }
}
