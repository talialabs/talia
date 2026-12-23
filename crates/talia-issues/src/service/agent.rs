//! What only the agents' tools ask of the service: which tracker holds a key,
//! which issue a URL names, and the few facts a link keeps (`projectScope`,
//! `resolveUrl`, `linkMetadata`).

use std::sync::{Arc, LazyLock};

use regex::Regex;
use serde_json::{Value, json};
use talia_prims::js::{decode_uri_component, trim};
use url::Url;

use super::{IssueService, Served};
use crate::error::IssueError;

/// A key with its team's prefix, as Linear and Jira write them.
static PREFIXED_KEY: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?i)^[a-z][a-z0-9_]*-[0-9]+$").ok());

/// The issue a URL names, as far as its words say.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Link {
    pub tracker: &'static str,
    pub host: String,
    pub scope: String,
    pub key: String,
    /// The workspace or site of a tracker whose team keys repeat across them.
    pub workspace: Option<String>,
    /// Another spelling of the scope, which a binding may keep instead.
    pub alias: Option<String>,
}

/// `parseIssuePath`: a git host's issue, whose groups are the repository and
/// the number.
fn on_path(url: &Url, tracker: &'static str) -> Option<Link> {
    static GITHUB: LazyLock<Option<Regex>> =
        LazyLock::new(|| Regex::new(r"^/([^/]+/[^/]+)/issues/([0-9]+)(?:/|$)").ok());
    static GITLAB: LazyLock<Option<Regex>> = LazyLock::new(|| {
        Regex::new(r"^/([^/]+(?:/[^/]+)+)/-/(?:issues(?:/incident)?|work_items)/([0-9]+)(?:/|$)")
            .ok()
    });
    static GITCAFE: LazyLock<Option<Regex>> =
        LazyLock::new(|| Regex::new(r"^/([^/]+/[^/]+)/issues/([0-9]+)(?:/|$)").ok());
    static TANSTACK: LazyLock<Option<Regex>> =
        LazyLock::new(|| Regex::new(r"^/(?:@|%40)?([^/@%]+/[^/]+)/issues/([0-9]+)(?:/|$)").ok());
    static FORGEJO: LazyLock<Option<Regex>> =
        LazyLock::new(|| Regex::new(r"^/([^/]+(?:/[^/]+)+)/issues/([0-9]+)(?:/|$)").ok());
    // Work items belong to the project; a legacy host is the organization.
    static AZURE: LazyLock<Option<Regex>> =
        LazyLock::new(|| Regex::new(r"^/([^/]+/[^/]+)/_workitems/edit/([0-9]+)(?:/|$)").ok());
    static AZURE_LEGACY: LazyLock<Option<Regex>> =
        LazyLock::new(|| Regex::new(r"^/([^/]+)/_workitems/edit/([0-9]+)(?:/|$)").ok());
    if !matches!(url.scheme(), "https" | "http") {
        return None;
    }
    let route = match tracker {
        "github" => GITHUB.as_ref()?,
        "gitlab" if !url.path().starts_with("/groups/") => GITLAB.as_ref()?,
        "forgejo" => FORGEJO.as_ref()?,
        "gitcafe" => GITCAFE.as_ref()?,
        "tanstack-source" => TANSTACK.as_ref()?,
        "azure-devops" => {
            let host = url.host_str().unwrap_or_default().to_lowercase();
            let cloud = AZURE.as_ref()?;
            match host.ends_with(".visualstudio.com") && !cloud.is_match(url.path()) {
                true => AZURE_LEGACY.as_ref()?,
                false => cloud,
            }
        }
        _ => return None,
    };
    let found = route.captures(url.path())?;
    let number: u64 = found.get(2)?.as_str().parse().ok()?;
    // `Number.isSafeInteger`.
    if number == 0 || number > 9_007_199_254_740_991 {
        return None;
    }
    Some(Link {
        tracker,
        host: url.host_str()?.to_lowercase(),
        scope: found.get(1)?.as_str().to_lowercase(),
        key: number.to_string(),
        workspace: None,
        alias: None,
    })
}

/// An Azure DevOps work item, on any host: a Server runs on its own. A project
/// named with spaces arrives percent-encoded, as the binding's is not.
fn on_azure(url: &Url) -> Option<Link> {
    let mut link = on_path(url, "azure-devops")?;
    let scope: Vec<String> = link
        .scope
        .split('/')
        .map(|part| decode_uri_component(part).unwrap_or_else(|_| part.to_owned()))
        .collect();
    link.scope = scope.join("/").to_lowercase();
    // On legacy hosts the default collection is optional in a work item URL.
    if link.host.ends_with(".visualstudio.com") {
        link.alias = match link.scope.split_once('/') {
            Some(("defaultcollection", project)) if !project.contains('/') => {
                Some(project.to_owned())
            }
            Some(_) => None,
            None => Some(format!("defaultcollection/{}", link.scope)),
        };
    }
    Some(link)
}

/// An issue on GitCafe or TanStack Source, which only their own hosts have.
fn on_hosted(url: &Url, host: &str) -> Option<Link> {
    if matches!(host, "git.cafe" | "staging.git.cafe") {
        let mut link = on_path(url, "gitcafe")?;
        // Spelt as a remote is: no part may hide a space or another part.
        let mut scope = Vec::new();
        for part in link.scope.split('/') {
            let part = decode_uri_component(part).ok()?;
            if part.contains(|c: char| c == '/' || js_space(c)) {
                return None;
            }
            scope.push(part);
        }
        link.scope = scope.join("/").to_lowercase();
        return Some(link);
    }
    (host == "source.tanstack.com")
        .then(|| on_path(url, "tanstack-source"))
        .flatten()
}

/// What `\s` of a JavaScript pattern takes.
fn js_space(c: char) -> bool {
    c == '\u{feff}' || (c.is_whitespace() && c != '\u{85}')
}

/// A git host's issue whose host says which forge it is.
fn on_known_host(url: &Url) -> Option<Link> {
    let host = url.host_str()?.to_lowercase();
    let github = host == "github.com"
        || host.ends_with(".ghe.com")
        || host.split('.').any(|label| label == "github");
    // Those whose routes others take on any host are asked first.
    let link = on_hosted(url, &host).or_else(|| on_azure(url));
    // GitLab's path is its own, on any host.
    let link = link.or_else(|| on_path(url, "gitlab"));
    let link = link.or_else(|| github.then(|| on_path(url, "github")).flatten());
    // `/issues/` is too generic to believe from a host not named for Forgejo.
    let forgejo = host == "codeberg.org"
        || host
            .split('.')
            .any(|label| matches!(label, "forgejo" | "gitea"));
    link.or_else(|| forgejo.then(|| on_path(url, "forgejo")).flatten())
}

/// The team of a key such as `ENG-7`.
fn team(key: &str) -> Option<&str> {
    static KEY: LazyLock<Option<Regex>> =
        LazyLock::new(|| Regex::new(r"^([A-Z][A-Z0-9_]*)-[1-9][0-9]*$").ok());
    Some(KEY.as_ref()?.captures(key)?.get(1)?.as_str())
}

/// Linear's and Jira's issue URLs.
fn on_standalone(url: &Url) -> Option<Link> {
    if url.scheme() != "https" {
        return None;
    }
    let host = url.host_str()?.to_lowercase();
    let mut parts = url.path().split('/').skip(1);
    let (tracker, own, workspace, key) = if host == "linear.app" && url.port().is_none() {
        let workspace = parts.next().filter(|it| !it.is_empty())?;
        if parts.next()? != "issue" {
            return None;
        }
        ("linear", "linear.app", workspace.to_owned(), parts.next()?)
    } else if host.ends_with(".atlassian.net") {
        if parts.next()? != "browse" {
            return None;
        }
        ("jira", "atlassian.net", host.clone(), parts.next()?)
    } else {
        return None;
    };
    Some(Link {
        tracker,
        host: own.to_owned(),
        scope: team(key)?.to_owned(),
        key: key.to_owned(),
        workspace: Some(workspace),
        alias: None,
    })
}

/// The URL's `host:port`, as a binding of a server with a port keeps it.
fn authority(url: &Url) -> String {
    let host = url.host_str().unwrap_or_default().to_lowercase();
    match url.port() {
        Some(port) => format!("{host}:{port}"),
        None => host,
    }
}

fn resolve_failure(detail: impl Into<String>, not_found: bool) -> IssueError {
    let mut error = IssueError::operation("resolveUrl", detail);
    if not_found && let IssueError::Operation { reason, .. } = &mut error {
        *reason = Some("not-found");
    }
    error
}

/// The answer for a URL that `served` reads.
fn resolved(served: &Served, scope: &str, key: &str, writable: bool) -> Value {
    json!({
        "projectId": served.project_id,
        "tracker": served.api.kind(),
        "host": served.host,
        "scope": scope,
        "key": key,
        "writable": writable,
    })
}

impl IssueService {
    async fn supported(
        &self,
        only: Option<&str>,
        hosts: Option<(&str, &str)>,
    ) -> Result<Vec<Served>, IssueError> {
        let bound = self.projects(only, &[], None).await?;
        let on = |served: &Served| {
            hosts.is_none_or(|(host, authority)| served.host == host || served.host == authority)
        };
        Ok(bound.supported.into_iter().filter(on).collect())
    }

    /// Where a key is read: the named project's tracker.
    ///
    /// # Errors
    ///
    /// When the project has no tracker, or not the one asked for.
    pub async fn project_scope(
        &self,
        project_id: &str,
        scope: Option<&str>,
        key: Option<&str>,
    ) -> Result<Value, IssueError> {
        let supported = self.supported(Some(project_id), None).await?;
        if supported.is_empty() {
            return Err(IssueError::unsupported_tracker());
        }
        let named = scope.map(|scope| trim(scope).to_lowercase());
        let key = key.map(trim);
        let own = match &named {
            Some(named) => supported
                .iter()
                .find(|served| served.scope.to_lowercase() == *named),
            None => {
                let prefix = key.map(str::to_lowercase).unwrap_or_default();
                let prefixed =
                    key.is_some_and(|key| PREFIXED_KEY.as_ref().is_some_and(|it| it.is_match(key)));
                supported
                    .iter()
                    .find(|served| prefix.starts_with(&format!("{}-", served.scope.to_lowercase())))
                    .or_else(|| {
                        supported.iter().find(|served| {
                            !prefixed || matches!(served.api.kind(), "linear" | "jira")
                        })
                    })
            }
        };
        let Some(own) = own else {
            let detail = match scope {
                None => format!(
                    "This project does not track {}. Name the project bound to its team, or pass the issue's URL.",
                    key.unwrap_or_default()
                ),
                Some(scope) => {
                    let mut scopes: Vec<&str> = Vec::new();
                    for served in &supported {
                        if !scopes.contains(&served.scope.as_str()) {
                            scopes.push(&served.scope);
                        }
                    }
                    format!(
                        "This project does not track {}. Use one of: {}.",
                        trim(scope),
                        scopes.join(", ")
                    )
                }
            };
            let mut error = IssueError::operation("scope", detail);
            if let IssueError::Operation { reason, .. } = &mut error {
                *reason = Some("not-found");
            }
            return Err(error);
        };
        Ok(json!({
            "projectId": project_id,
            "tracker": own.api.kind(),
            "host": own.host,
            "scope": own.scope,
        }))
    }

    /// The issue a URL names, read through whichever project is a checkout of
    /// its repository; read-only when none is.
    ///
    /// # Errors
    ///
    /// When the URL names no issue a project here reads.
    pub async fn resolve_url(
        &self,
        value: &str,
        preferred: Option<&str>,
    ) -> Result<Value, IssueError> {
        let unknown = || resolve_failure("This is not a recognised issue URL.", true);
        let url = Url::parse(value).map_err(|_| unknown())?;
        let mut link = on_known_host(&url).or_else(|| on_standalone(&url));
        if link.is_none() {
            // A project on the host vouches for one its name does not.
            let host = url.host_str().unwrap_or_default().to_lowercase();
            let on_host = self
                .supported(None, Some((&host, &authority(&url))))
                .await?;
            link = on_host
                .iter()
                .find_map(|served| on_path(&url, served.api.kind()));
        }
        let link = link.ok_or_else(unknown)?;

        let authority = authority(&url);
        let on_tracker: Vec<Served> = self
            .supported(None, Some((&link.host, &authority)))
            .await?
            .into_iter()
            .filter(|served| served.api.kind() == link.tracker)
            .collect();
        let on_authority: Vec<Served> = on_tracker
            .iter()
            .filter(|served| served.host == authority)
            .cloned()
            .collect();
        let on_tracker = match on_authority.is_empty() {
            true => on_tracker,
            false => on_authority,
        };
        let first = |candidates: &[&Served]| {
            let wanted = candidates
                .iter()
                .find(|served| Some(served.project_id.as_str()) == preferred);
            wanted
                .or_else(|| candidates.first())
                .map(|it| (*it).clone())
        };
        let scope = link.scope.to_lowercase();
        // The project that lends its checkout, the scope it reads and whether
        // the issue is one of its own.
        let serve = |candidates: Vec<&Served>| -> Option<(Served, bool)> {
            let own: Vec<&Served> = candidates
                .iter()
                .copied()
                .filter(|served| served.scope.to_lowercase() == scope)
                .collect();
            let alias = || {
                let other: Vec<&Served> = candidates
                    .iter()
                    .copied()
                    .filter(|served| Some(served.scope.to_lowercase()) == link.alias)
                    .collect();
                first(&other)
            };
            if let Some(own) = first(&own).or_else(alias) {
                return Some((own, true));
            }
            let mut lender = first(&candidates)?;
            lender.scope.clone_from(&link.scope);
            Some((lender, false))
        };

        let Some(workspace) = &link.workspace else {
            let (served, writable) = serve(on_tracker.iter().collect()).ok_or_else(|| {
                resolve_failure(
                    format!(
                        "No project in T3 Code is on {0}. Add any {0} project to read its issues.",
                        link.host
                    ),
                    false,
                )
            })?;
            return Ok(resolved(&served, &served.scope, &link.key, writable));
        };

        // Team keys repeat across workspaces and each account reaches one: the
        // accounts are tried in order of preference.
        let canonical = |detail: &Value| {
            let url = Url::parse(detail["url"].as_str()?).ok()?;
            on_standalone(&url)?.workspace
        };
        let exact = on_tracker
            .iter()
            .filter(|served| served.scope.to_lowercase() == scope);
        let preferred_of = |served: &&Served| Some(served.project_id.as_str()) == preferred;
        let ordered = exact
            .clone()
            .filter(preferred_of)
            .chain(exact)
            .chain(on_tracker.iter().filter(preferred_of))
            .chain(&on_tracker);
        let mut accounts: Vec<Option<&str>> = Vec::new();
        for served in ordered {
            if !accounts.contains(&served.account.as_deref()) {
                accounts.push(served.account.as_deref());
            }
        }
        let elsewhere = || {
            resolve_failure(
                "This issue URL does not belong to the connected workspace.",
                true,
            )
        };
        if accounts.is_empty() {
            // No project is bound to the tracker: the caller's project reads
            // the link with the environment's credential.
            let unsupported = IssueError::unsupported_tracker;
            let preferred = preferred.ok_or_else(unsupported)?;
            let tracker = self.standalone(link.tracker).ok_or_else(unsupported)?;
            let (served, writable) = self
                .require_unbound(preferred, tracker, None, &link.scope)
                .await?;
            let issue = self
                .detail_of(&served, &link.key, writable, "resolveUrl")
                .await?;
            if canonical(&issue).as_ref() != Some(workspace) {
                return Err(elsewhere());
            }
            let mut answer = resolved(&served, &served.scope, &link.key, writable);
            answer["issue"] = issue;
            return Ok(answer);
        }
        let mut failure: Option<IssueError> = None;
        for account in accounts {
            let of_account = on_tracker
                .iter()
                .filter(|served| served.account.as_deref() == account);
            let Some((served, writable)) = serve(of_account.collect()) else {
                continue;
            };
            let mut at_link = served.clone();
            at_link.scope.clone_from(&link.scope);
            let read = self.detail_of(&at_link, &link.key, writable, "resolveUrl");
            match read.await {
                Ok(mut issue) if canonical(&issue).as_ref() == Some(workspace) => {
                    issue["scope"] = json!(served.scope);
                    let mut answer = resolved(&served, &served.scope, &link.key, writable);
                    answer["issue"] = issue;
                    return Ok(answer);
                }
                Ok(_) => {}
                // Another workspace's account not having the key is a miss,
                // not why the link failed.
                Err(error) => {
                    let missed = |it: &IssueError| {
                        matches!(
                            it,
                            IssueError::Operation {
                                reason: Some("not-found"),
                                ..
                            }
                        )
                    };
                    if failure.as_ref().is_none_or(missed) {
                        failure = Some(error);
                    }
                }
            }
        }
        Err(failure.unwrap_or_else(elsewhere))
    }

    /// The title, URL and name a link keeps.
    ///
    /// # Errors
    ///
    /// When the project has no such tracker or the issue cannot be read.
    pub async fn link_metadata(
        &self,
        project_id: &str,
        tracker: &str,
        host: &str,
        scope: &str,
        key: &str,
    ) -> Result<Value, IssueError> {
        let (served, writable) = self.require(project_id, tracker, Some(host), scope).await?;
        if let Some(link) = served.api.link(served.at(key)).await {
            return link.map_err(|error| served.error("detail", &error));
        }
        let issue = self.detail_of(&served, key, writable, "detail").await?;
        Ok(json!({
            "title": issue["title"],
            "url": issue["url"],
            "displayKey": issue["displayKey"],
        }))
    }

    /// One fresh read of an issue, as `issues.detail` answers it.
    async fn detail_of(
        &self,
        served: &Served,
        key: &str,
        writable: bool,
        operation: &'static str,
    ) -> Result<Value, IssueError> {
        let api = Arc::clone(&served.api);
        let issue = api.issue(served.at(key)).await;
        let issue = issue.map_err(|error| served.error(operation, &error))?;
        Ok(Self::detail_value(served, writable, &issue))
    }
}

#[cfg(test)]
mod tests;
