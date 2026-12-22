//! What the lookup reads from one checkout, all through `git`.

use std::collections::HashMap;
use std::path::Path;
use std::sync::OnceLock;
use std::time::Duration;

use talia_git::{Done, GitDriver, Invoke};

use super::ids::RepositoryIds;

const TIMEOUT: Duration = Duration::from_secs(5);

pub(super) struct Repo<'a> {
    git: &'a GitDriver,
    cwd: &'a Path,
    environment: &'a HashMap<String, String>,
    pub ids: &'a RepositoryIds,
    /// Read once: whether an empty `remote.<name>.url` drops the ones before it.
    empty_url_resets: OnceLock<bool>,
}

/// Since 2.46.
fn resets_urls(version: &str) -> bool {
    let numbers = version.strip_prefix("git version ").unwrap_or_default();
    let mut numbers = numbers.split('.').map(|n| n.parse::<u32>().ok());
    matches!(
        (numbers.next().flatten(), numbers.next().flatten()),
        (Some(major), Some(minor)) if major > 2 || (major == 2 && minor >= 46)
    )
}

impl<'a> Repo<'a> {
    pub fn new(
        git: &'a GitDriver,
        cwd: &'a str,
        environment: &'a HashMap<String, String>,
        ids: &'a RepositoryIds,
    ) -> Self {
        Self {
            git,
            cwd: Path::new(cwd),
            environment,
            ids,
            empty_url_resets: OnceLock::new(),
        }
    }

    pub fn folder(&self) -> &'a Path {
        self.cwd
    }

    pub fn env(&self, name: &str) -> Option<String> {
        self.environment.get(name).cloned()
    }

    /// `None` when git could not be run at all.
    async fn run<I: AsRef<std::ffi::OsStr>>(
        &self,
        args: impl IntoIterator<Item = I>,
    ) -> Option<Done> {
        let invoke = Invoke::new("GitManager.lookupPullRequest", self.cwd, args)
            .allow_failure()
            .timeout(TIMEOUT)
            .max_output(1024 * 1024);
        self.git.run(invoke).await.ok()
    }

    /// The output of a command that succeeded.
    pub async fn output<I: AsRef<std::ffi::OsStr>>(
        &self,
        args: impl IntoIterator<Item = I>,
    ) -> Option<String> {
        let done = self.run(args).await?;
        (done.exit_code == 0 && !done.stdout_truncated).then_some(done.stdout)
    }

    /// `git config --get`, trimmed; `None` when unset or empty.
    pub async fn config(&self, key: &str) -> Option<String> {
        let done = self.run(["config", "--get", key]).await?;
        let value = done.stdout.trim_ascii();
        (!value.is_empty()).then(|| value.to_owned())
    }

    /// The URL git fetches from, as configured, before any `insteadOf`.
    pub async fn remote_url(&self, name: &str) -> Option<String> {
        let key = format!("remote.{name}.url");
        let listed = self.output(["config", "-z", "--get-all", &key]).await?;
        let mut urls: Vec<&str> = listed.split('\0').collect();
        urls.pop();
        let mut start = 0;
        if urls.contains(&"") && self.empty_url_resets().await {
            start = urls
                .iter()
                .rposition(|url| url.is_empty())
                .map_or(0, |at| at + 1);
        }
        let first = urls.get(start)?.split('\n').next().unwrap_or_default();
        let first = talia_prims::js::trim(first);
        (!first.is_empty()).then(|| first.to_owned())
    }

    async fn empty_url_resets(&self) -> bool {
        if let Some(known) = self.empty_url_resets.get() {
            return *known;
        }
        let Some(version) = self.output(["version"]).await else {
            return false;
        };
        *self.empty_url_resets.get_or_init(|| resets_urls(&version))
    }

    /// The names of the remotes, the longest first.
    pub async fn remotes(&self) -> Vec<String> {
        let listed = self.output(["remote"]).await.unwrap_or_default();
        let mut names: Vec<String> = listed
            .split('\n')
            .map(str::trim_ascii)
            .filter(|name| !name.is_empty())
            .map(str::to_owned)
            .collect();
        names.sort_by_key(|name| std::cmp::Reverse(name.len()));
        names
    }

    /// `git remote -v` and the remotes `gh` was told to use.
    pub async fn resolution_inputs(&self) -> (String, String) {
        let remotes = self.output(["remote", "-v"]).await;
        let resolved = self
            .output(["config", "--get-regexp", "^remote\\..*\\.gh-resolved$"])
            .await;
        (remotes.unwrap_or_default(), resolved.unwrap_or_default())
    }

    /// Whether `ancestor` is one of `commit`; `None` when git cannot say.
    pub async fn is_ancestor(&self, ancestor: &str, commit: &str) -> Option<bool> {
        let done = self
            .run(["merge-base", "--is-ancestor", ancestor, commit])
            .await?;
        match done.exit_code {
            0 => Some(true),
            1 => Some(false),
            _ => None,
        }
    }

    /// The branch this one was cut from, as it was recorded.
    pub async fn branch_base(&self, branch: &str) -> Option<String> {
        match self.config(&format!("branch.{branch}.t3-merge-base")).await {
            Some(base) => Some(base),
            None => self.config(&format!("branch.{branch}.gh-merge-base")).await,
        }
    }

    pub async fn head_commit(&self) -> Option<String> {
        let found = self
            .output(["rev-parse", "--verify", "--quiet", "HEAD^{commit}"])
            .await?;
        Some(found.trim_ascii().to_owned())
    }

    /// The default branch of the primary remote.
    pub async fn default_branch(&self) -> Option<String> {
        let remotes = self.remotes().await;
        let primary = match remotes.iter().any(|name| name == "origin") {
            true => "origin",
            false => remotes.first()?.as_str(),
        };
        let prefix = format!("refs/remotes/{primary}/");
        let target = self
            .output(["symbolic-ref", "--quiet", &format!("{prefix}HEAD")])
            .await?;
        target.trim_ascii().strip_prefix(&prefix).map(str::to_owned)
    }
}
