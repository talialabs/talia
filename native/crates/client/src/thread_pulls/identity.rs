//! The repository a project is a checkout of (`RepositoryIdentity`), as far as a pull request's
//! address is built from it, and how the shell stream's later answer about it is taken in
//! (`mergeShellSnapshotProjects`).

use std::sync::Arc;

use serde::Deserialize;

use super::url;
use crate::wire::Project;

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct Identity {
    pub canonical_key: String,
    pub locator: Locator,
    /// The repository's page, where the server found it out.
    pub web_url: Option<String>,
    /// The top folder of the checkout.
    pub root_path: Option<String>,
    /// The repository this one is a fork of, which its copies are grouped under.
    pub origin: Option<Origin>,
    pub display_name: Option<String>,
    pub provider: Option<String>,
    pub owner: Option<String>,
    pub name: Option<String>,
    /// The fork the checkout's `origin` names, where that is another repository.
    pub origin: Option<Box<Origin>>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct Origin {
    pub canonical_key: String,
    pub remote_url: String,
    pub display_name: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct Origin {
    pub canonical_key: String,
    pub display_name: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct Locator {
    pub remote_url: String,
}

impl Identity {
    /// `owner/name`, as it is shown.
    #[must_use]
    pub fn repository(&self) -> Option<String> {
        match (&self.display_name, &self.owner, &self.name) {
            (Some(shown), ..) => Some(shown.clone()),
            (None, Some(owner), Some(name)) if !owner.is_empty() && !name.is_empty() => {
                Some(format!("{owner}/{name}"))
            }
            _ => None,
        }
    }

    fn forge(&self) -> &str {
        self.provider.as_deref().unwrap_or("unknown")
    }

    /// What its pull requests are called.
    #[must_use]
    pub fn singular(&self) -> &'static str {
        match self.forge() {
            "gitlab" => "merge request",
            "github" | "bitbucket" | "azure-devops" | "forgejo" | "gitcafe" | "cursor-origin"
            | "tanstack-source" => "pull request",
            _ => "change request",
        }
    }

    /// The host its pull requests are on (`changeRequestHost`).
    #[must_use]
    pub fn host(&self) -> String {
        if self.forge() == "forgejo" {
            // A server mounted on a port says so only in its web address or an HTTP remote.
            let web = self.web_url.as_deref().and_then(url::web);
            let remote = url::web(&self.locator.remote_url);
            if let Some(host) = web.or(remote).as_ref().and_then(url::with_port) {
                return host;
            }
        }
        let first = self.canonical_key.split('/').next().unwrap_or_default();
        match first.trim() {
            "" => self.forge().to_owned(),
            host => host.to_lowercase(),
        }
    }

    /// The address of the pull request of this number (`changeRequestUrl`); `None` where the forge
    /// is not known.
    #[must_use]
    pub fn pull_url(&self, number: u64) -> Option<String> {
        let repository = self.repository()?;
        let host = self.host();
        let web = self.web_url.as_deref().filter(|url| !url.is_empty());
        let below = |web: &str, route: &str| format!("{}/{route}", web.trim_end_matches('/'));
        let origin = |host: &str| remote_origin(host, &self.locator.remote_url);
        Some(match self.forge() {
            "github" => match web {
                Some(web) => below(web, &format!("pull/{number}")),
                None => {
                    if !plain_path(&repository) {
                        return None;
                    }
                    format!("{}/{repository}/pull/{number}", origin(&host))
                }
            },
            "gitlab" => match web {
                Some(web) => below(web, &format!("-/merge_requests/{number}")),
                None => {
                    let host = match host.as_str() {
                        "altssh.gitlab.com" => "gitlab.com",
                        host => host,
                    };
                    format!("{}/{repository}/-/merge_requests/{number}", origin(host))
                }
            },
            "bitbucket" => match web {
                Some(web) => below(web, &format!("pull-requests/{number}")),
                None => format!("https://{host}/{repository}/pull-requests/{number}"),
            },
            "azure-devops" => match web {
                Some(web) => below(web, &format!("pullrequest/{number}")),
                None => {
                    let written = format!("{host}/{repository}").to_lowercase();
                    let written = url::azure_key(&written).unwrap_or(written);
                    let (host, path) = written.split_once('/')?;
                    format!("{}/{path}/pullrequest/{number}", origin(host))
                }
            },
            "forgejo" => match web {
                Some(web) => below(web, &format!("pulls/{number}")),
                None => format!("{}/{repository}/pulls/{number}", origin(&host)),
            },
            "gitcafe" => match web {
                Some(web) => below(web, &format!("pulls/{number}")),
                None => format!("https://{host}/{repository}/pulls/{number}"),
            },
            "cursor-origin" => format!("https://cursor.com/codebase/{repository}/pull/{number}"),
            "tanstack-source" => match web {
                Some(web) => {
                    let web = url::without_private(web.trim_end_matches('/'));
                    below(web, &format!("pull/{number}"))
                }
                None => {
                    let repository = url::without_private(url::without_owner_mark(&repository));
                    format!("https://{host}/@{repository}/pull/{number}")
                }
            },
            _ => return None,
        })
    }
}

/// Two segments of the characters a GitHub name has, so that nothing in it is read as a path, a
/// query or a fragment.
fn plain_path(repository: &str) -> bool {
    let segments: Vec<&str> = repository.split('/').collect();
    segments.len() == 2
        && segments.iter().all(|segment| {
            !matches!(*segment, "" | "." | "..")
                && segment
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"_.-".contains(&byte))
        })
}

/// An HTTP remote on `host` names the server's web origin, port included; an SSH one does not.
fn remote_origin(host: &str, remote: &str) -> String {
    if let Some(remote) = url::web(remote) {
        let bare = remote.host_str().unwrap_or_default();
        let ported = url::with_port(&remote).unwrap_or_default();
        if bare.eq_ignore_ascii_case(host) || ported.eq_ignore_ascii_case(host) {
            return remote.origin().ascii_serialization();
        }
    }
    format!("https://{host}")
}

/// A snapshot or an update that does not know the repository yet keeps what was known of the same
/// folder.
pub(crate) fn retain(known: &[Arc<Project>], project: &mut Project) {
    if project.repository_identity.is_some() {
        return;
    }
    let old = known
        .iter()
        .find(|old| old.id == project.id && old.workspace_root == project.workspace_root);
    project.repository_identity = old.and_then(|old| old.repository_identity.clone());
}

/// The snapshot that only says which repositories the projects are: for the folders in
/// `resolved` it is exact, also when it says none; else it only fills in. Whether anything changed.
pub(crate) fn resolve(
    projects: &mut [Arc<Project>],
    answered: &[Project],
    resolved: &[String],
) -> bool {
    let mut changed = false;
    for project in projects {
        let found = answered
            .iter()
            .find(|one| one.id == project.id && one.workspace_root == project.workspace_root);
        let Some(found) = found else { continue };
        let exact = resolved.contains(&project.workspace_root);
        let fills = project.repository_identity.is_none() && found.repository_identity.is_some();
        if (exact || fills) && project.repository_identity != found.repository_identity {
            Arc::make_mut(project).repository_identity = found.repository_identity.clone();
            changed = true;
        }
    }
    changed
}
