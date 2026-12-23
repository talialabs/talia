//! What an action has to do with change requests. Pull requests on GitHub,
//! GitLab, Bitbucket, Azure DevOps, Cursor Origin, Forgejo and TanStack Source
//! are opened (`pull_request.rs`); anything else is answered as upstream
//! answers on a server without a login for that forge.

use std::path::Path;
use std::sync::LazyLock;

use regex::Regex;
use serde_json::json;
use talia_app::RpcError;
use talia_contracts_rpc::GitManagerFailureReason;
use talia_git::{GitDriver, StatusDetails};
use talia_kernel::{ForgeFailure, PullRequestCreation};
use talia_vcs::recognize_remote;
use url::Url;

use crate::failed::{Failed, manager};
use crate::pull_request::PullRequests;

/// The public hosts of the forges, and where each has its change requests.
static ROUTES: LazyLock<[(&str, &str, Option<Regex>); 7]> = LazyLock::new(|| {
    [
        ("github.com", "github", r"^/[^/]+/[^/]+/pull/(\d+)(?:/|$)"),
        (
            "gitlab.com",
            "gitlab",
            r"^/[^/]+(?:/[^/]+)+/-/merge_requests/(\d+)(?:/|$)",
        ),
        (
            "bitbucket.org",
            "bitbucket",
            r"^/[^/]+/[^/]+/pull-requests/(\d+)(?:/|$)",
        ),
        (
            "codeberg.org",
            "forgejo",
            r"^/[^/]+(?:/[^/]+)+/pulls/(\d+)(?:/|$)",
        ),
        ("git.cafe", "gitcafe", r"^/[^/]+/[^/]+/pulls?/(\d+)(?:/|$)"),
        (
            "cursor.com",
            "cursor-origin",
            r"^/codebase/[^/]+/[^/]+/pull/(\d+)(?:/|$)",
        ),
        (
            "source.tanstack.com",
            "tanstack-source",
            r"^/(?:@|%40)?[^/@%]+/[^/]+/pull/(\d+)(?:/|$)",
        ),
    ]
    .map(|(host, kind, route)| (host, kind, Regex::new(route).ok()))
});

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

    /// The forge a change request's URL is on, when that is a forge's own
    /// public host.
    fn of_url(url: &str) -> Option<Self> {
        let parsed = Url::parse(url).ok()?;
        if !matches!(parsed.scheme(), "http" | "https") {
            return None;
        }
        let mut host = parsed.host_str()?.to_lowercase();
        if host == "www.cursor.com" {
            host = "cursor.com".to_owned();
        }
        let (_, kind, route) = ROUTES.iter().find(|(known, _, _)| *known == host)?;
        let number = route.as_ref()?.captures(parsed.path())?.get(1)?;
        number.as_str().parse::<u64>().ok().filter(|n| *n > 0)?;
        // Cursor Origin's pages are not on its git host, which it is known by.
        if *kind == "cursor-origin" {
            host = "origin.cursor.com".to_owned();
        }
        Some(Self {
            kind: (*kind).to_owned(),
            host,
        })
    }

    pub fn is_same_kind(&self, other: &Self) -> bool {
        self.kind == other.kind
    }

    pub fn is_github(&self) -> bool {
        self.kind == "github"
    }

    /// `github`, `gitlab` and so on; `unknown`.
    pub fn kind(&self) -> &str {
        &self.kind
    }

    /// The forge's name, as people write it.
    pub fn label(&self) -> &'static str {
        match self.kind.as_str() {
            "github" => "GitHub",
            "gitlab" => "GitLab",
            "bitbucket" => "Bitbucket",
            "azure-devops" => "Azure DevOps",
            "forgejo" => "Forgejo",
            "gitcafe" => "GitCafe",
            "cursor-origin" => "Cursor Origin",
            "tanstack-source" => "TanStack Source",
            _ => "This repository's host",
        }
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
    pub fn no_login(&self, cwd: &Path, operation: &str, reference: &str, gh: bool) -> Failed {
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
            ("gitcafe", _) => (
                None,
                "This server cannot check out or open GitCafe pull requests yet.".to_owned(),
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
            "reference": transport_safe(reference),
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

/// The refusal or silence of GitHub or GitLab as the client hears it.
pub(crate) fn forge_failed(cwd: &Path, provider: &str, failure: ForgeFailure) -> Failed {
    let ForgeFailure {
        operation,
        reference,
        detail,
        reason,
        cause,
    } = failure;
    let message = format!("Source control provider {provider} failed in {operation}: {detail}");
    let mut error = json!({
        "_tag": "SourceControlProviderError",
        "provider": provider,
        "operation": operation,
        "cwd": cwd.to_string_lossy(),
        "detail": detail,
    });
    if let Some(reference) = reference {
        error["reference"] = transport_safe(&reference).into();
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

/// What somebody typed, fit to be sent in an error: no control characters, and
/// no secrets of a URL (`transportSafeSourceControlErrorValue`).
fn transport_safe(value: &str) -> String {
    const LIMIT: usize = 256;
    let printable = value.replace(|c: char| c < ' ' || c == '\x7f', " ");
    let words = printable.split(is_js_space).filter(|word| !word.is_empty());
    let mut safe = words.collect::<Vec<_>>().join(" ");
    if let Ok(mut url) = Url::parse(&safe) {
        // Both fail only for a URL that has no place for them.
        let _ = url.set_username("");
        let _ = url.set_password(None);
        url.set_query(None);
        url.set_fragment(None);
        safe = url.into();
    }
    let mut units = 0;
    let end = safe.char_indices().find(|(_, c)| {
        units += c.len_utf16();
        units > LIMIT
    });
    if let Some((end, _)) = end {
        safe.truncate(end);
    }
    safe
}

fn is_js_space(c: char) -> bool {
    talia_prims::js::trim(c.encode_utf8(&mut [0; 4])).is_empty()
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
        let provider = match forge.kind.as_str() {
            "github" => "github",
            "gitlab" => "gitlab",
            "bitbucket" => "bitbucket",
            "azure-devops" => "azure-devops",
            "cursor-origin" => "cursor-origin",
            "forgejo" => "forgejo",
            "tanstack-source" => "tanstack-source",
            _ => return None,
        };
        let creation = self.creation?;
        Some(PullRequests {
            provider,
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

    /// The forge that knows `reference`: the checkout's, unless it is a URL on
    /// the public host of another (`changeRequestProvider`).
    pub async fn forge_of(&self, reference: &str) -> Result<Forge, Failed> {
        let own = self.forge().await?;
        Ok(match Forge::of_url(reference) {
            Some(named) if !named.is_same_kind(&own) => named,
            _ => own,
        })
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
    use super::{Forge, repository_path, transport_safe};

    #[test]
    fn forges_of_urls() {
        let kind = |url: &str| Forge::of_url(url).map(|forge| forge.kind);
        for (url, forge) in [
            ("https://github.com/acme/site/pull/7/files", Some("github")),
            (
                "https://gitlab.com/a/b/c/-/merge_requests/3",
                Some("gitlab"),
            ),
            (
                "https://www.cursor.com/codebase/acme/site/pull/7/changes",
                Some("cursor-origin"),
            ),
            ("https://cursor.com/codebase/acme/site", None),
            ("https://origin.cursor.com/acme/site/pull/7", None),
            ("https://github.com/acme/site/issues/7", None),
            ("https://github.com/acme/site/pull/0", None),
            ("https://git.example.com/acme/site/pull/7", None),
            ("7", None),
        ] {
            assert_eq!(kind(url).as_deref(), forge, "{url}");
        }
        let origin = Forge::of_url("https://cursor.com/codebase/acme/site/pull/7");
        assert_eq!(origin.unwrap().host, "origin.cursor.com");
    }

    #[test]
    fn typed_references() {
        for (typed, sent) in [
            ("a\n b", "a b"),
            (
                "https://me:secret@github.com/a/b/pull/1?token=x#y",
                "https://github.com/a/b/pull/1",
            ),
        ] {
            assert_eq!(transport_safe(typed), sent);
        }
        assert_eq!(transport_safe(&"x".repeat(300)).len(), 256);
    }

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
