//! What an action has to do with change requests. Pull requests on GitHub are
//! opened (`pull_request.rs`); anything else is answered as upstream answers
//! on a server without a login for that forge.

use std::path::Path;

use serde_json::json;
use talia_app::RpcError;
use talia_contracts_rpc::GitManagerFailureReason;
use talia_git::{GitDriver, StatusDetails};
use talia_kernel::{ForgeFailure, PullRequestCreation};
use talia_vcs::recognize_remote;

use crate::failed::{Failed, manager};
use crate::pull_request::PullRequests;

/// What a forge calls its change requests.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Terms {
    pub short: &'static str,
    pub with_article: &'static str,
    pub singular: &'static str,
}

/// The forge of the checkout's remotes.
#[derive(Clone, Debug)]
pub(crate) struct Forge {
    kind: String,
    host: String,
}

impl Forge {
    fn unknown() -> Self {
        Self {
            kind: "unknown".to_owned(),
            host: String::new(),
        }
    }

    pub fn is_github(&self) -> bool {
        self.kind == "github"
    }

    pub fn terms(&self) -> Terms {
        let (short, with_article, singular) = match self.kind.as_str() {
            "gitlab" => ("MR", "an MR", "merge request"),
            "unknown" => ("change request", "a change request", "change request"),
            _ => ("PR", "a PR", "pull request"),
        };
        Terms {
            short,
            with_article,
            singular,
        }
    }

    /// The answer to anything that needs the forge's API.
    fn no_login(&self, cwd: &Path, operation: &str, reference: &str, gh: bool) -> Failed {
        let host = &self.host;
        let (reason, detail, cause) = match (self.kind.as_str(), gh) {
            ("github", false) => (
                Some("missing-tool"),
                "No GitHub credential on the server. Set GH_TOKEN, or install the GitHub CLI and \
                 run `gh auth login`."
                    .to_owned(),
                Some((
                    "GitHubCliMissingError",
                    format!(
                        "No GitHub credential for {host}: set GH_TOKEN, or install the GitHub CLI \
                         and run `gh auth login`."
                    ),
                )),
            ),
            ("github", true) => {
                let detail = format!(
                    "No GitHub credential for {host}: run `gh auth login --hostname {host}`."
                );
                (
                    Some("unauthenticated"),
                    detail.clone(),
                    Some(("GitHubNotSignedInError", detail)),
                )
            }
            ("unknown", _) => (
                None,
                "No unknown source control provider is registered.".to_owned(),
                None,
            ),
            _ => (
                None,
                "No login for this host is available on the server.".to_owned(),
                None,
            ),
        };
        let kind = self.kind.as_str();
        let message = format!("Source control provider {kind} failed in {operation}: {detail}");
        let mut error = json!({
            "_tag": "SourceControlProviderError",
            "provider": kind,
            "operation": operation,
            "cwd": cwd.to_string_lossy(),
            "reference": reference,
            "detail": detail,
        });
        if let Some(reason) = reason {
            error["reason"] = reason.into();
        }
        if let Some((name, message)) = cause {
            error["cause"] = json!({ "name": name, "message": message });
        }
        Failed {
            message,
            error: RpcError::Fail(error),
        }
    }
}

/// GitHub's refusal or silence as the client hears it.
pub(crate) fn forge_failed(cwd: &Path, failure: ForgeFailure) -> Failed {
    let ForgeFailure {
        operation,
        reference,
        detail,
        reason,
        cause,
    } = failure;
    let message = format!("Source control provider github failed in {operation}: {detail}");
    let mut error = json!({
        "_tag": "SourceControlProviderError",
        "provider": "github",
        "operation": operation,
        "cwd": cwd.to_string_lossy(),
        "detail": detail,
    });
    if let Some(reference) = reference {
        error["reference"] = reference.into();
    }
    if let Some(reason) = reason {
        error["reason"] = reason.into();
    }
    if let Some((name, message)) = cause {
        error["cause"] = json!({ "name": name, "message": message });
    }
    Failed {
        message,
        error: RpcError::Fail(error),
    }
}

/// The path of a repository on a host, as two remotes of one repository share
/// it; `None` for a path on this machine.
fn repository_path(url: &str) -> Option<String> {
    let url = url.trim();
    let path = if let Some((_, rest)) = url.split_once("://") {
        let (host, path) = rest.split_once('/')?;
        if host.is_empty() {
            return None;
        }
        path
    } else {
        let (host, path) = url.split_once(':')?;
        if host.contains('/') {
            return None;
        }
        path
    };
    let path = path.trim_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    (!path.is_empty()).then(|| path.to_lowercase())
}

/// What a change request would be made from and in.
pub(crate) struct ChangeRequests<'a> {
    pub git: &'a GitDriver,
    pub cwd: &'a Path,
    /// Whether `gh` is installed, which changes what a missing login is called.
    pub gh: bool,
    /// Who talks to GitHub, when anybody does.
    pub creation: Option<&'a dyn PullRequestCreation>,
}

impl<'a> ChangeRequests<'a> {
    /// What opens pull requests of this checkout, if they can be.
    pub fn pull_requests(&self, forge: &Forge) -> Option<PullRequests<'a>> {
        let creation = self.creation.filter(|_| forge.is_github())?;
        Some(PullRequests {
            git: self.git,
            cwd: self.cwd,
            creation,
        })
    }

    /// `selectProviderContext`: `origin`'s forge, else the first one known.
    pub async fn forge(&self) -> Result<Forge, Failed> {
        let remotes = match self.git.list_remotes(self.cwd).await {
            Ok(remotes) => remotes,
            Err(error) if error.is_cancelled() => return Err(error.into()),
            Err(_) => return Ok(Forge::unknown()),
        };
        let known: Vec<(&str, Forge)> = remotes
            .iter()
            .filter_map(|remote| {
                let info = recognize_remote(&remote.url)?;
                let base = info.base_url.to_string();
                let host = base
                    .split_once("://")
                    .map_or(base.as_str(), |(_, host)| host);
                let forge = Forge {
                    kind: info.kind.to_string(),
                    host: host.to_owned(),
                };
                Some((remote.name.as_str(), forge))
            })
            .collect();
        let chosen = known
            .iter()
            .find(|(name, _)| *name == "origin")
            .or_else(|| known.iter().find(|(_, forge)| forge.kind != "unknown"))
            .or_else(|| known.first());
        Ok(chosen.map_or_else(Forge::unknown, |(_, forge)| forge.clone()))
    }

    /// Whether pushing to `remote` makes a branch of another repository than
    /// `origin`'s.
    async fn crosses_repositories(&self, remote: &str) -> Result<bool, Failed> {
        if remote == "origin" {
            return Ok(false);
        }
        let remotes = self.git.list_remotes(self.cwd).await?;
        let path = |name: &str| {
            let remote = remotes.iter().find(|remote| remote.name == name)?;
            repository_path(&remote.url)
        };
        Ok(match (path(remote), path("origin")) {
            (Some(there), Some(origin)) => there != origin,
            (Some(_), None) => remotes.len() > 1,
            _ => false,
        })
    }

    /// `ensurePrHeadIsNotBase`: asked before anything is committed or pushed
    /// for a change request.
    pub async fn ensure_not_base(
        &self,
        forge: &Forge,
        status: &StatusDetails,
        branch: &str,
    ) -> Result<(), Failed> {
        let target = self
            .git
            .resolve_push_target(self.cwd, branch, status.has_upstream)
            .await?;
        let Some(target) = target else {
            return Ok(());
        };
        let upstream = status.upstream_ref.as_deref();
        let remote = &target.remote_name;
        let base = if let Some(requests) = self.pull_requests(forge) {
            let tracking = format!("{remote}/{}", target.branch_name);
            let head = requests.head(branch, Some(&tracking), Some(remote)).await;
            if head.cross_repository {
                return Ok(());
            }
            let base = requests.base(branch, upstream, &head).await?.branch;
            // One that is open already may be added to.
            if base != target.branch_name || requests.open_of(&head, None).await?.is_some() {
                return Ok(());
            }
            base
        } else {
            if self.crosses_repositories(remote).await? {
                return Ok(());
            }
            let recorded = self
                .git
                .recorded_change_request_base(self.cwd, branch, upstream, Some(remote))
                .await?;
            let base = match recorded {
                Some(recorded) => recorded.branch,
                None => self.git.default_change_request_base(self.cwd).await?,
            };
            if base != target.branch_name {
                return Ok(());
            }
            // Whether a change request is open already is the forge's to say.
            if forge.kind != "unknown" {
                let head = &target.branch_name;
                return Err(forge.no_login(self.cwd, "listChangeRequests", head, self.gh));
            }
            base
        };
        let label = forge.terms().with_article;
        Err(manager(
            "runStackedAction",
            &self.cwd.to_string_lossy(),
            format!("{base} is the base branch. Check out a feature branch to create {label}."),
            Some(GitManagerFailureReason::HeadIsBase),
            None,
        ))
    }

    /// `runPrStep` where nobody can open one, which never gets as far as trying.
    /// `pushed_to` is the push remote and the branch there, when the push went
    /// to one that the branch does not track.
    pub async fn open(
        &self,
        forge: &Forge,
        status: &StatusDetails,
        branch: &str,
        pushed_to: Option<(&str, &str)>,
        told: &mut (dyn FnMut(String) + Send),
    ) -> Failed {
        let upstream = match pushed_to {
            Some((remote, full)) => Some((remote.to_owned(), full)),
            None => {
                let key = status.upstream_ref.as_deref().unwrap_or_default();
                key.split_once('/')
                    .map(|(remote, _)| (remote.to_owned(), key))
            }
        };
        let head = upstream
            .and_then(|(remote, full)| full.strip_prefix(&format!("{remote}/")))
            .unwrap_or(branch);
        if forge.kind != "unknown" {
            return forge.no_login(self.cwd, "listChangeRequests", head, self.gh);
        }
        if status.has_upstream && pushed_to.is_none() && status.ahead_count > 0 {
            let commits = status.ahead_count;
            let plural = if commits == 1 { "" } else { "s" };
            return manager(
                "runPrStep",
                &self.cwd.to_string_lossy(),
                format!(
                    "The branch has {commits} unpushed commit{plural}. Push before opening the PR."
                ),
                Some(GitManagerFailureReason::UnpushedCommits),
                None,
            );
        }
        let terms = forge.terms();
        told(format!("Generating {} content...", terms.short));
        told(format!("Creating {}...", terms.singular));
        forge.no_login(self.cwd, "createChangeRequest", head, self.gh)
    }
}

#[cfg(test)]
mod tests {
    use super::repository_path;

    #[test]
    fn paths() {
        for url in [
            "git@github.com:Acme/Widgets.git",
            "https://github.com/acme/widgets/",
            "ssh://git@github.com:22/acme/widgets",
        ] {
            assert_eq!(
                repository_path(url).as_deref(),
                Some("acme/widgets"),
                "{url}"
            );
        }
        assert_eq!(repository_path("/srv/git/widgets.git"), None);
        assert_eq!(repository_path("file:///srv/widgets.git"), None);
    }
}
