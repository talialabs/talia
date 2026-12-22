//! Which forge serves a remote whose host names none, by what the forges' tools
//! hold, and where a repository's web pages are when its remote does not say:
//! each forge's `refineRepositoryIdentity` and `refineUnknownRemote`, composed
//! as `server.ts:487-507` does.

use std::collections::HashMap;
use std::ffi::OsString;
use std::sync::Arc;

use serde_json::json;
use talia_contracts::{RepositoryIdentity, TrimmedNonEmptyString};
use talia_prims::Clock;
use url::Url;

use super::probe::Runner;
use super::{GITLAB, GITLAB_TOKENS, parse};
use crate::forgejo::ForgejoCli;
use crate::github::{CredentialError, GitHub, GitHubError};
use crate::remote;

/// What the logins of this machine say of remotes.
pub struct Claims {
    runner: Runner,
    github: GitHub,
    forgejo: ForgejoCli,
}

/// What a forge says of a remote.
struct Claim {
    forge: &'static str,
    web_url: Option<String>,
}

impl Claims {
    /// `environment` is what the tools run with.
    pub fn new(
        environment: Vec<(OsString, OsString)>,
        clock: Arc<dyn Clock>,
        github: GitHub,
    ) -> Self {
        let variables: HashMap<String, String> = environment
            .iter()
            .filter_map(|(name, value)| Some((name.to_str()?.into(), value.to_str()?.into())))
            .collect();
        Self {
            forgejo: ForgejoCli::new(variables, Arc::clone(&clock)),
            runner: Runner {
                env: environment,
                clock,
            },
            github,
        }
    }

    /// The identity as `dyn ForgeLogins` answers it.
    pub async fn refine(&self, mut identity: RepositoryIdentity) -> RepositoryIdentity {
        let url = identity.locator.remote_url.to_string();
        let root = identity.root_path.as_ref().map(ToString::to_string);
        let named = identity.provider.as_ref().map(|kind| kind.as_str());
        let claim = match (named, root) {
            (Some("cursor-origin"), _) => remote::path_from_url(&url).map(|path| Claim {
                forge: "cursor-origin",
                web_url: Some(format!("https://cursor.com/codebase/{path}")),
            }),
            (Some("forgejo"), Some(root)) => self.forgejo(&root, &url).await,
            (None | Some("unknown"), Some(root)) => self.unknown(&root, &url).await,
            _ => None,
        };
        if let Some(claim) = claim {
            identity.provider = serde_json::from_value(json!(claim.forge)).ok();
            if let Some(web_url) = claim.web_url {
                identity.web_url = TrimmedNonEmptyString::new(web_url).ok();
            }
        }
        identity
    }

    /// The first forge, in upstream's order, that holds a login for the host.
    async fn unknown(&self, root: &str, url: &str) -> Option<Claim> {
        let host = remote::remote_host(url)?;
        let claimed = |forge| {
            Some(Claim {
                forge,
                web_url: None,
            })
        };
        if self.github_holds(url, &host).await {
            return claimed("github");
        }
        if self.gitlab_holds(root, url, &host).await {
            return claimed("gitlab");
        }
        self.forgejo(root, url).await
    }

    /// A host turned off in Settings counts too, so that what fails there names
    /// the setting.
    async fn github_holds(&self, url: &str, host: &str) -> bool {
        let api = remote::api_host_for_remote(url);
        let held = self
            .github
            .credential(api.as_deref().unwrap_or(host), None)
            .await;
        matches!(
            held,
            Ok(_)
                | Err(GitHubError::Credential(
                    CredentialError::HostDisabled { .. }
                ))
        )
    }

    async fn gitlab_holds(&self, root: &str, url: &str, host: &str) -> bool {
        if !self.runner.found(GITLAB.cli.executable) {
            return false;
        }
        let spelled = spelled_host(url, host);
        let default = self
            .runner
            .variable("GITLAB_HOST")
            .map(str::trim)
            .filter(|named| !named.is_empty())
            .map_or_else(|| "gitlab.com".to_owned(), host_of);
        // A token of the environment is the default host's alone.
        let cleared = GITLAB_TOKENS.map(|name| (name, ""));
        let env: &[(&str, &str)] = match host_of(&spelled) == default {
            true => &[],
            false => &cleared,
        };
        let args = ["auth", "status", "--hostname", &spelled];
        let ran = self
            .runner
            .run(
                GITLAB.cli.executable,
                &args,
                root.as_ref(),
                env,
                GITLAB.cli.timeout,
            )
            .await;
        ran.is_ok_and(|ran| {
            parse::gitlab_hosts(&ran.combined())
                .iter()
                .any(|(each, account)| account.is_some() && each == host)
        })
    }

    /// The login also says where the pages are: an SSH remote names no web
    /// server, and an instance may sit below a path.
    async fn forgejo(&self, root: &str, url: &str) -> Option<Claim> {
        let target = self.forgejo.target_at(root, url).await.ok()?;
        let base = target.base_url.trim_end_matches('/');
        let (path, ssh) = forgejo_path(url)?;
        let below = Url::parse(base).ok()?;
        let below = below.path().trim_matches('/');
        let path = match path
            .strip_prefix(below)
            .and_then(|rest| rest.strip_prefix('/'))
        {
            Some(rest) if !ssh && !below.is_empty() => rest,
            _ => path.as_str(),
        };
        Some(Claim {
            forge: "forgejo",
            web_url: Some(format!("{base}/{path}")),
        })
    }
}

/// The repository's path and whether SSH is how it is reached
/// (`parseForgejoRemote`).
fn forgejo_path(url: &str) -> Option<(String, bool)> {
    let (path, ssh) = match url.split_once("://") {
        Some(_) => {
            let parsed = Url::parse(url).ok()?;
            (
                parsed.path().trim_matches('/').to_owned(),
                parsed.scheme() == "ssh",
            )
        }
        None => (url.split_once(':')?.1.to_owned(), true),
    };
    let path = path.strip_suffix(".git").map(str::to_owned).unwrap_or(path);
    Some((path, ssh))
}

/// The host as the remote spells it: `glab` matches no other spelling
/// (`remoteRefinementArgs`).
fn spelled_host(url: &str, host: &str) -> String {
    let url = url.trim();
    let written = match url.split_once("://") {
        Some((_, rest)) => {
            let authority = rest.split('/').next().unwrap_or_default();
            authority
                .rsplit_once('@')
                .map_or(authority, |(_, host)| host)
        }
        None => match url.split_once('@') {
            Some((user, rest)) if !user.contains([':', '/']) => rest,
            _ => url,
        },
    };
    match written.get(..host.len()) {
        Some(start) if start.eq_ignore_ascii_case(host) => start.to_owned(),
        _ => host.to_owned(),
    }
}

/// `GitLabCli.hostOf`.
fn host_of(value: &str) -> String {
    let value = value.trim().to_lowercase();
    let value = value
        .split_once("://")
        .map_or(value.as_str(), |(_, rest)| rest);
    value.split('/').next().unwrap_or(value).to_owned()
}
