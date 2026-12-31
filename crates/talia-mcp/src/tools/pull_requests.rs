//! `link_pull_request`, `link_pull_requests`, `unlink_pull_request`,
//! `unlink_pull_requests`, `list_thread_pull_requests`, `watch_pull_request`
//! and `unwatch_pull_request`
//! (`toolkits/pullRequests/handlers.ts`, `pullRequest/pullRequestTarget.ts`).
//!
//! These tools declare their failures as errors, so the agent reads the
//! message alone.

use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{Map, Value, json};
use talia_app::{Registry, Want};
use talia_contracts::ThreadPullRequestLinkSource as Source;
use talia_contracts::{
    OrchestrationProjectShell, OrchestrationV2AppThreadLineageRelationshipToParent as Relationship,
    PullRequestState, RepositoryIdentity, SourceControlProviderKind,
};
use talia_fold::{
    PullRequestKey, azure_key, change_request_key, pull_request_key, pull_request_links,
};
use talia_kernel::{PullRequestActions, WATCHED_DETAIL};
use talia_model::{PullRequestLink, Thread, ThreadId};
use talia_prims::js;
use talia_settlement::{Chain, resolve_chains, visible};
use url::Url;

use super::access::{Calling, DispatchFailure, Services, id_argument, own_or, unavailable};
use super::forge::message_of;
use super::output;
use super::routed::{Check, add_routed_with};
use crate::caller::Caller;
use crate::tool::{Tool, ToolCall, ToolError, ToolOutput};

/// How many links one call of the list answers with.
const PAGE: usize = 50;
/// What a delegated child is asked to end with, so that its parent learns of
/// the pull request.
pub(super) const CHILD_REPORT: &str =
    "End your reply with: PR <full URL>, head <SHA>, checks and reviews <state>.";

/// What a new watch says of a head whose listed checks passed, or that lists
/// none.
struct Early {
    /// As the answer's `checksState` has it.
    state: Option<&'static str>,
    /// Whether the watch starts as one of running checks.
    pending: bool,
    next: String,
}

/// Unlike upstream: the summary goes by the checks the host lists, and a
/// required one may not have begun. `detail` is the host's [`WATCHED_DETAIL`].
/// `None` where that changes nothing.
fn not_begun(detail: Result<Value, Value>, passing: bool) -> Option<Early> {
    let unread = match &detail {
        Ok(detail) => detail["requiredChecksUnread"] == true,
        Err(_) => true,
    };
    if unread {
        // Without a check there is no pass to take back, and the watch waits.
        return passing.then(|| Early {
            state: None,
            pending: false,
            next: "The checks listed on this head pass, but which checks are required could not be confirmed, so do not take it as passed: one may not have begun. Confirm it on the host before you act on it; no wake may come for checks that already pass.".to_owned(),
        });
    }
    let detail = detail.ok()?;
    let names = detail["missingRequiredChecks"].as_array()?;
    let names: Vec<&str> = names.iter().filter_map(Value::as_str).collect();
    if names.is_empty() {
        return None;
    }
    let checks = detail["checks"].as_array();
    let any = |is: fn(&Value) -> bool| checks.is_some_and(|checks| checks.iter().any(is));
    // The watch does not count such a head's checks as running, and says
    // nothing of an approval that was already missing when it began.
    let (pending, then) = if any(|check| check["placeholder"] == true) {
        (
            false,
            "Whether workflows on this head wait for a maintainer's approval could not be read, so no wake may come: check that on the host and tell the user.",
        )
    } else if any(|check| check["status"] == "action-required") {
        (
            false,
            "Workflows on this head wait for a maintainer to approve them, and no wake comes until someone does: tell the user.",
        )
    } else {
        (
            true,
            "End your turn; the watch wakes you when the checks have passed, when one fails, or when one does not come.",
        )
    };
    Some(Early {
        state: Some("pending"),
        pending,
        next: format!(
            "Not every required check has begun on this head, so do not take it as passed. Still to come: {}. {then}",
            names.join(", ")
        ),
    })
}

#[derive(Clone, Copy)]
enum Which {
    Link,
    LinkMany,
    Unlink,
    UnlinkMany,
    List,
    Watch,
    Unwatch,
}

struct PullRequestTool {
    services: Arc<Services>,
    /// Watching reads the pull request before it starts.
    actions: Want<dyn PullRequestActions>,
    which: Which,
}

pub(super) fn register(app: &mut Registry, services: &Arc<Services>) {
    let actions = app.wants::<dyn PullRequestActions>();
    // Its refusals are plain text, also those of a linked environment.
    for (name, which) in [
        ("link_pull_request", Which::Link),
        ("link_pull_requests", Which::LinkMany),
        ("unlink_pull_request", Which::Unlink),
        ("unlink_pull_requests", Which::UnlinkMany),
        ("list_thread_pull_requests", Which::List),
        ("watch_pull_request", Which::Watch),
        ("unwatch_pull_request", Which::Unwatch),
    ] {
        let check = match which {
            Which::List => Check::Reads,
            _ => Check::Writes,
        };
        let tool = PullRequestTool {
            services: Arc::clone(services),
            actions: actions.clone(),
            which,
        };
        add_routed_with(app, services, name, check, plain, tool);
    }
}

/// The agent's own words for a failure that the shared rules write as JSON.
pub(super) fn plain(error: ToolError) -> ToolError {
    match error {
        ToolError::Failure { tag, text } if tag == "OrchestratorMcpFailure" => {
            let written = serde_json::from_str::<Value>(&text).ok();
            let message = written.and_then(|it| it["message"].as_str().map(str::to_owned));
            ToolError::Failure {
                tag,
                text: message.unwrap_or(text),
            }
        }
        other => other,
    }
}

pub(super) fn failure(tag: &str, message: &str) -> ToolError {
    ToolError::Failure {
        tag: tag.to_owned(),
        text: message.to_owned(),
    }
}

#[derive(Debug)]
pub(super) enum TargetError {
    UrlInvalid,
    Incomplete,
    HostRequired,
    UrlUnavailable,
    RepositoryInvalid,
}

impl From<TargetError> for ToolError {
    fn from(error: TargetError) -> Self {
        let (tag, message) = match error {
            TargetError::UrlInvalid => (
                "PullRequestUrlInvalidError",
                "This is not a recognised pull request URL. For other HTTP(S) URLs, also pass repository and number.",
            ),
            TargetError::Incomplete => (
                "PullRequestTargetIncompleteError",
                "Pass either url, or both repository and number.",
            ),
            TargetError::HostRequired => (
                "PullRequestHostRequiredError",
                "This thread's project has no recognised remote. Pass host or url.",
            ),
            TargetError::UrlUnavailable => (
                "PullRequestUrlUnavailableError",
                "This thread's project is on a host with no known pull request URL shape. Pass url.",
            ),
            TargetError::RepositoryInvalid => (
                "PullRequestRepositoryInvalidError",
                "Pass repository as owner/repo, without the host.",
            ),
        };
        failure(tag, message)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Forge {
    GitHub,
    GitLab,
    Forgejo,
    Bitbucket,
    CursorOrigin,
    AzureDevOps,
    TanStack,
    GitCafe,
    /// A forge whose pull request URLs this does not write.
    Other,
}

/// The forge a host's name alone says it is (`recognizeRemote`).
fn forge_of_host(host: &str) -> Option<Forge> {
    let labelled = |name: &str| host.split('.').any(|label| label == name);
    let under = |domain: &str| host.ends_with(domain);
    if host == "github.com" || under(".ghe.com") || labelled("github") {
        Some(Forge::GitHub)
    } else if host == "gitlab.com" || host == "altssh.gitlab.com" || labelled("gitlab") {
        Some(Forge::GitLab)
    } else if host == "codeberg.org" || labelled("forgejo") || labelled("gitea") {
        Some(Forge::Forgejo)
    } else if host == "bitbucket.org" || under(".bitbucket.org") || labelled("bitbucket") {
        Some(Forge::Bitbucket)
    } else if host == "dev.azure.com"
        || under(".dev.azure.com")
        || under(".visualstudio.com")
        || matches!(
            host,
            "git.cafe" | "staging.git.cafe" | "origin.cursor.com" | "source.tanstack.com"
        )
    {
        Some(Forge::Other)
    } else {
        None
    }
}

/// The forge of one of the public hosts (`findByPublicHost`).
fn forge_of_public_host(host: &str) -> Option<Forge> {
    match host {
        "github.com" => Some(Forge::GitHub),
        "gitlab.com" => Some(Forge::GitLab),
        "codeberg.org" => Some(Forge::Forgejo),
        "bitbucket.org" => Some(Forge::Bitbucket),
        "origin.cursor.com" => Some(Forge::CursorOrigin),
        "git.cafe" => Some(Forge::GitCafe),
        "source.tanstack.com" => Some(Forge::TanStack),
        _ => None,
    }
}

/// What the project's remote says of where its pull requests are.
pub(super) struct Remote<'a> {
    pub identity: &'a RepositoryIdentity,
    forge: Option<Forge>,
    pub host: Option<String>,
}

pub(super) fn remote(project: Option<&OrchestrationProjectShell>) -> Option<Remote<'_>> {
    let identity = project?.repository_identity.as_ref()?.as_ref()?;
    let forge = identity.provider.as_ref().and_then(|kind| {
        let kind: &SourceControlProviderKind = kind;
        match kind.as_str() {
            "github" => Some(Forge::GitHub),
            "gitlab" => Some(Forge::GitLab),
            "forgejo" => Some(Forge::Forgejo),
            "bitbucket" => Some(Forge::Bitbucket),
            "cursor-origin" => Some(Forge::CursorOrigin),
            "azure-devops" => Some(Forge::AzureDevOps),
            "tanstack-source" => Some(Forge::TanStack),
            "gitcafe" => Some(Forge::GitCafe),
            "unknown" => None,
            _ => Some(Forge::Other),
        }
    });
    let named = identity.canonical_key.split('/').next();
    let host = identity.provider.as_ref().and_then(|_| {
        let host = named.map(js::trim).filter(|host| !host.is_empty());
        host.map(js::to_lower_case)
    });
    Some(Remote {
        identity,
        forge,
        host,
    })
}

impl Remote<'_> {
    /// `repositorySelector`: what the host's tools take to name the project's
    /// repository.
    fn selector(&self) -> Option<String> {
        let identity = self.identity;
        let filled = |text: &&str| !text.is_empty();
        let display = identity.display_name.as_deref().filter(filled);
        let path = || {
            display.map(str::to_owned).or_else(|| {
                let owner = identity.owner.as_deref().filter(filled)?;
                let name = identity.name.as_deref().filter(filled)?;
                Some(format!("{owner}/{name}"))
            })
        };
        match self.forge {
            // `az` takes a name; the checkout says the organization and project.
            Some(Forge::AzureDevOps) => {
                let last = || display?.split('/').rfind(|part| *part != "_git");
                let name = identity.name.as_deref().filter(filled).or_else(last);
                let name = name.filter(filled)?;
                Some(js::decode_uri_component(name).unwrap_or_else(|_| name.to_owned()))
            }
            Some(Forge::GitCafe) => {
                let decoded = path()?
                    .split('/')
                    .map(|part| {
                        let part = js::decode_uri_component(part).ok()?;
                        let split = |c: char| c == '/' || js::is_js_whitespace(c);
                        (!part.contains(split)).then_some(part)
                    })
                    .collect::<Option<Vec<_>>>()?
                    .join("/");
                let name = decoded.strip_suffix(".git").unwrap_or(&decoded);
                (!name.is_empty()).then(|| name.to_owned())
            }
            _ => path(),
        }
    }

    /// `pullRequestSyncKey`, for a host whose tools name a repository by
    /// something other than its path: a name with no `/` that is the project's
    /// own stands for that path.
    fn own_path(&self, host: Option<&str>, repository: &str) -> Option<(&str, &str)> {
        if !matches!(self.forge, Some(Forge::AzureDevOps | Forge::GitCafe))
            || repository.contains('/')
            || js::to_lower_case(repository) != js::to_lower_case(&self.selector()?)
        {
            return None;
        }
        let (own_host, path) = self.identity.canonical_key.split_once('/')?;
        // `isProjectHost`: Azure serves one organization under two hosts.
        let serves = |host: &str| {
            let host = js::to_lower_case(host);
            let own = pull_request_key(own_host, path, 1, None);
            let full = own.repository.as_str();
            let below = full.split_once('/').map(|(_, below)| below);
            self.host.as_deref() == Some(host.as_str())
                || !host.contains('/')
                    && [Some(full), below]
                        .into_iter()
                        .flatten()
                        .any(|path| pull_request_key(&host, path, 1, None) == own)
        };
        host.is_none_or(serves).then_some((own_host, path))
    }
}

fn hostname(host: &str) -> Option<String> {
    let url = Url::parse(&format!("https://{host}")).ok()?;
    url.host_str().map(str::to_owned)
}

/// `remoteWebOrigin`: the remote's own scheme and port when it is a web
/// address on that host.
fn web_origin(host: &str, remote_url: Option<&str>) -> String {
    let remote = remote_url.and_then(|url| Url::parse(url).ok());
    remote
        .filter(|url| matches!(url.scheme(), "http" | "https"))
        .filter(|url| url.host_str() == hostname(host).as_deref())
        .map_or_else(
            || format!("https://{host}"),
            |url| url.origin().ascii_serialization(),
        )
}

/// Whether a repository path has the forge's shape.
fn fits(forge: Forge, repository: &str) -> bool {
    let segments: Vec<&str> = repository.split('/').collect();
    let named = |segment: &&str| {
        !matches!(*segment, "" | "." | "..")
            && segment
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
    };
    let long_enough = match forge {
        Forge::GitLab => segments.len() >= 2,
        _ => segments.len() == 2,
    };
    long_enough && segments.iter().all(named)
}

fn written_url(forge: Forge, origin: &str, repository: &str, number: u64) -> Option<String> {
    let route = match forge {
        Forge::GitHub | Forge::CursorOrigin => "pull",
        Forge::GitLab => "-/merge_requests",
        Forge::Forgejo => "pulls",
        Forge::Bitbucket => "pull-requests",
        Forge::AzureDevOps | Forge::TanStack | Forge::GitCafe | Forge::Other => return None,
    };
    fits(forge, repository).then(|| format!("{origin}/{repository}/{route}/{number}"))
}

/// `canonicalizeGitCafePullRequestUrl`: GitCafe's own hosts have one spelling.
fn gitcafe_url(key: &PullRequestKey) -> Option<String> {
    matches!(key.host.as_str(), "git.cafe" | "staging.git.cafe").then(|| {
        format!(
            "https://{}/{}/pulls/{}",
            key.host, key.repository, key.number
        )
    })
}

/// `changeRequestUrl` of the definition of each forge.
fn change_request_url(
    forge: Forge,
    host: &str,
    repository: &str,
    number: u64,
    remote_url: Option<&str>,
) -> Option<String> {
    match forge {
        // Every spelling of a repository is written as `dev.azure.com`'s.
        Forge::AzureDevOps => {
            let written = format!("{host}/{repository}");
            let key = azure_key(&written).unwrap_or(written);
            let (host, path) = key.split_once('/')?;
            let origin = web_origin(host, remote_url);
            Some(format!("{origin}/{path}/pullrequest/{number}"))
        }
        // The owner is written with an `@`, and a private companion is not named.
        Forge::TanStack => {
            let repository = repository
                .strip_prefix('@')
                .or_else(|| repository.strip_prefix("%40"))
                .unwrap_or(repository);
            let repository = repository.strip_suffix(".private").unwrap_or(repository);
            (1..=(1 << 53) - 1)
                .contains(&number)
                .then(|| format!("https://{host}/@{repository}/pull/{number}"))
        }
        Forge::GitCafe => {
            let url = format!("https://{host}/{repository}/pulls/{number}");
            let canonical = change_request_key(&url).and_then(|key| gitcafe_url(&key));
            Some(canonical.unwrap_or(url))
        }
        // Its pages are not on its git host.
        Forge::CursorOrigin => {
            written_url(forge, "https://cursor.com/codebase", repository, number)
        }
        _ => written_url(forge, &web_origin(host, remote_url), repository, number),
    }
}

pub(super) struct Target {
    pub key: PullRequestKey,
    pub url: String,
}

/// `resolveTarget`: which pull request the arguments name.
pub(super) fn resolve(
    input: &Map<String, Value>,
    project: Option<&OrchestrationProjectShell>,
) -> Result<Target, TargetError> {
    let number = input.get("number").and_then(Value::as_u64);
    let given = id_argument(input, "repository");
    let remote = remote(project);
    if let Some(url) = id_argument(input, "url") {
        if let Some(key) = change_request_key(url) {
            let url = gitcafe_url(&key).unwrap_or_else(|| url.to_owned());
            return Ok(Target { key, url });
        }
        // Any other page, if the pull request is named beside it.
        let parsed = Url::parse(url).map_err(|_| TargetError::UrlInvalid)?;
        let host = parsed.host_str().ok_or(TargetError::UrlInvalid)?;
        let authority = match parsed.port() {
            Some(port) => format!("{host}:{port}"),
            None => host.to_owned(),
        };
        let known = forge_of_host(host).is_some()
            || remote.as_ref().is_some_and(|remote| {
                remote.forge.is_some() && remote.host.as_deref() == Some(authority.as_str())
            });
        let (Some(repository), Some(number)) = (given, number) else {
            return Err(TargetError::UrlInvalid);
        };
        if known || !matches!(parsed.scheme(), "http" | "https") {
            return Err(TargetError::UrlInvalid);
        }
        return Ok(Target {
            key: pull_request_key(&authority, repository, number, None),
            url: url.to_owned(),
        });
    }
    let host = id_argument(input, "host");
    let project_host = remote.as_ref().and_then(|remote| remote.host.as_deref());
    let on_project_host = match (host, project_host) {
        (Some(host), Some(project)) => hostname(host) == hostname(project),
        _ => true,
    };
    // A bare number names a pull request of the project's own repository.
    let default = remote
        .as_ref()
        .filter(|_| on_project_host)
        .and_then(Remote::selector);
    let repository = given.map(str::to_owned).or(default);
    let (Some(repository), Some(number)) = (repository, number) else {
        return Err(TargetError::Incomplete);
    };
    let own = remote
        .as_ref()
        .and_then(|remote| remote.own_path(host, &repository))
        .map(|(host, path)| pull_request_key(host, path, number, None));
    let (host, repository) = match own {
        Some(key) => (key.host, key.repository),
        None => {
            let host = host.or(project_host).ok_or(TargetError::HostRequired)?;
            (js::to_lower_case(host), js::to_lower_case(&repository))
        }
    };
    let on_gitcafe = || {
        let name = hostname(&host);
        matches!(name.as_deref(), Some("git.cafe" | "staging.git.cafe")).then_some(Forge::GitCafe)
    };
    let forge = forge_of_public_host(&host)
        .or_else(on_gitcafe)
        .or_else(|| remote.as_ref().and_then(|remote| remote.forge))
        .filter(|forge| *forge != Forge::Other)
        .ok_or(TargetError::UrlUnavailable)?;
    let remote_url = remote
        .as_ref()
        .map(|remote| remote.identity.locator.remote_url.as_str());
    let url = change_request_url(forge, &host, &repository, number, remote_url)
        .ok_or(TargetError::RepositoryInvalid)?;
    Ok(Target {
        key: pull_request_key(&host, &repository, number, Some(&url)),
        url,
    })
}

fn key_of(link: &PullRequestLink) -> PullRequestKey {
    pull_request_key(&link.host, &link.repository, link.number, Some(&link.url))
}

/// A link the user sees to this pull request.
fn is_linked(links: &[PullRequestLink], key: &PullRequestKey) -> bool {
    visible(links).iter().any(|link| key_of(link) == *key)
}

fn state_name(state: PullRequestState) -> &'static str {
    match state {
        PullRequestState::Open => "open",
        PullRequestState::Closed => "closed",
        PullRequestState::Merged => "merged",
    }
}

fn asked_states(input: &Map<String, Value>) -> Vec<&str> {
    let states = input.get("states").and_then(Value::as_array);
    states
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect()
}

fn position(link: &PullRequestLink) -> String {
    format!(
        "{} {} {} {:010}",
        link.linked_at,
        link.host.as_str(),
        link.repository.as_str(),
        link.number
    )
}

/// As JavaScript's `<` orders strings.
fn compare(left: &str, right: &str) -> std::cmp::Ordering {
    left.encode_utf16().cmp(right.encode_utf16())
}

/// `entryOf`.
fn entry(link: &PullRequestLink, chains: &[Chain<'_>]) -> Value {
    let key = key_of(link);
    let stack = chains
        .iter()
        .filter(|chain| chain.layers.len() > 1)
        .find_map(|chain| {
            let at = chain.layers.iter().position(|layer| key_of(layer) == key)?;
            Some(json!({
                "kind": if chain.native { "native" } else { "derived" },
                "position": chain.depths[at] + 1,
                "size": chain.layers.len(),
            }))
        });
    let snapshot = link.snapshot.as_ref();
    json!({
        "host": key.host,
        "repository": link.repository,
        "number": link.number,
        "url": link.url,
        "source": link.source,
        "watching": link.watch.is_some(),
        "state": snapshot.map(|it| state_name(it.state)),
        "title": snapshot.map(|it| &it.title),
        "headBranch": snapshot.map(|it| &it.head_branch),
        "baseBranch": snapshot.map(|it| &it.base_branch),
        "isDraft": snapshot.map(|it| it.is_draft),
        "stack": stack,
    })
}

/// `listThreadPullRequests`: a page after the cursor's place in an order that
/// unlinking does not shift.
fn listed(links: &[PullRequestLink], input: &Map<String, Value>) -> Value {
    let chains = resolve_chains(links);
    let states = asked_states(input);
    let cursor = input.get("cursor").and_then(Value::as_str);
    let mut after: Vec<(String, &PullRequestLink)> = visible(links)
        .into_iter()
        .filter(|link| {
            let state = link
                .snapshot
                .as_ref()
                .map_or("open", |it| state_name(it.state));
            states.is_empty() || states.contains(&state)
        })
        .map(|link| (position(link), link))
        .filter(|(position, _)| cursor.is_none_or(|cursor| compare(position, cursor).is_gt()))
        .collect();
    after.sort_by(|left, right| compare(&left.0, &right.0));
    let page = &after[..after.len().min(PAGE)];
    let shown: Vec<PullRequestKey> = page.iter().map(|(_, link)| key_of(link)).collect();
    let whole: Vec<Value> = chains
        .iter()
        .filter(|chain| chain.layers.iter().any(|it| shown.contains(&key_of(it))))
        .map(|chain| {
            let numbers: Vec<u64> = chain.layers.iter().map(|it| it.number).collect();
            json!({ "kind": if chain.native { "native" } else { "derived" }, "numbers": numbers })
        })
        .collect();
    let next = (after.len() > page.len()).then(|| page.last().map(|(position, _)| position));
    json!({
        "pullRequests": page.iter().map(|(_, link)| entry(link, &chains)).collect::<Vec<_>>(),
        "chains": whole,
        "nextCursor": next.flatten(),
    })
}

/// Numbers grouped by what they share, in the order each group first appears.
fn grouped<K: PartialEq>(rows: Vec<(K, u64)>) -> Vec<(K, Vec<u64>)> {
    let mut groups: Vec<(K, Vec<u64>)> = Vec::new();
    for (key, number) in rows {
        match groups.iter_mut().find(|(known, _)| *known == key) {
            Some((_, numbers)) => numbers.push(number),
            None => groups.push((key, vec![number])),
        }
    }
    groups
}

fn by_repository(targets: &[&Target]) -> Value {
    let rows = targets.iter().map(|target| {
        let repository = (target.key.host.clone(), target.key.repository.clone());
        (repository, target.key.number)
    });
    let groups = grouped(rows.collect()).into_iter();
    groups
        .map(|((host, repository), numbers)| {
            json!({ "host": host, "repository": repository, "numbers": numbers })
        })
        .collect()
}

impl PullRequestTool {
    /// The calling thread and the one the call is about (`writesThread`,
    /// `requireThread`).
    async fn thread(
        &self,
        caller: &Arc<Caller>,
        input: &Map<String, Value>,
        writes: bool,
    ) -> Result<(Option<Calling>, Thread), ToolError> {
        let named = id_argument(input, "threadId");
        let id = own_or(caller, named).map_err(plain)?;
        let calling = if writes {
            let calling = self.services.writing_caller(caller, Some(id)).await;
            Some(calling.map_err(plain)?)
        } else {
            None
        };
        let found = match ThreadId::try_from(id.to_owned()) {
            Ok(id) => self.services.reads()?.find_thread(&id).await,
            Err(_) => Ok(None),
        };
        match found.map_err(unavailable)? {
            Some(thread) if thread.deleted_at.is_none() => Ok((calling, thread)),
            _ => {
                let message = format!("Thread {id} was not found.");
                Err(plain(self.services.not_found(caller, id, &message).await))
            }
        }
    }

    async fn project_of(
        &self,
        thread: &Thread,
    ) -> Result<Option<OrchestrationProjectShell>, ToolError> {
        let listed = match self.services.projects.get() {
            Some(projects) => projects.list().await.map_err(unavailable)?,
            None => Vec::new(),
        };
        let own =
            |project: &OrchestrationProjectShell| project.id.as_str() == thread.project_id.as_str();
        Ok(listed.into_iter().find(own))
    }

    async fn dispatch(
        &self,
        calling: &Calling,
        thread: &Thread,
        key: &PullRequestKey,
        url: Option<&str>,
    ) -> Result<(), DispatchFailure> {
        let (kind, tag) = match url {
            Some(_) => ("thread.pull-request.link", "mcp-pr-link"),
            None => ("thread.pull-request.unlink", "mcp-pr-unlink"),
        };
        let uuid = self.services.env.get().uuids.v4();
        let mut command = json!({
            "type": kind,
            "commandId": format!("server:{tag}:{}:{uuid}", thread.id),
            "threadId": thread.id,
            "host": key.host,
            "repository": key.repository,
            "number": key.number,
        });
        if let Some(url) = url {
            command["url"] = url.into();
            command["source"] = "agent".into();
        }
        self.services.dispatch(calling, command).await.map(|_| ())
    }

    async fn link_to(
        &self,
        calling: &Calling,
        thread: &Thread,
        target: &Target,
    ) -> Result<(), ToolError> {
        let dispatched = self.dispatch(calling, thread, &target.key, Some(&target.url));
        dispatched.await.map_err(|_| {
            failure(
                "PullRequestLinkFailedError",
                "Could not link the pull request.",
            )
        })
    }

    /// Settled threads are not kept up to date, so linking one again is how an
    /// agent has its state read (`PullRequestSyncReactor.requestSync`).
    async fn read_again(&self, thread: &Thread, key: &PullRequestKey) {
        if let Some(actions) = self.actions.get() {
            let input = json!({
                "projectId": thread.project_id,
                "host": key.host,
                "repository": key.repository,
                "number": key.number,
            });
            // It only starts the read.
            let _ = actions.pull_requests("requestSync", input).await;
        }
    }

    async fn unlink_from(
        &self,
        calling: &Calling,
        thread: &Thread,
        key: &PullRequestKey,
    ) -> Result<(), ToolError> {
        let dispatched = self.dispatch(calling, thread, key, None);
        dispatched.await.map_err(|_| {
            failure(
                "PullRequestUnlinkFailedError",
                "Could not unlink the pull request.",
            )
        })
    }

    /// `PullRequestWatchService.setWatching`.
    async fn set_watching(
        &self,
        calling: &Calling,
        thread: &Thread,
        input: &Map<String, Value>,
        watching: bool,
    ) -> Result<Value, ToolError> {
        let failed = || {
            failure(
                "PullRequestWatchFailedError",
                "Could not change whether the pull request is watched.",
            )
        };
        let project = self.project_of(thread).await?;
        let target = resolve(input, project.as_ref())?;
        let links = pull_request_links(thread);
        let shown = || {
            links
                .iter()
                .filter(|link| link.source != Source::StackDismissed)
        };
        // A link made before a repository rename keeps the old name, while its
        // URL names the new one.
        let before = shown().find(|link| key_of(link) == target.key).or_else(|| {
            shown().find(|link| change_request_key(&link.url) == Some(target.key.clone()))
        });
        let key = before.map_or_else(|| target.key.clone(), key_of);
        if watching && thread.lineage.relationship_to_parent == Some(Relationship::Subagent) {
            return Err(failure(
                "PullRequestWatchFromSubagentError",
                "This thread is a subagent, so it cannot watch pull requests. Its parent thread owns the pull request: finish your task and report back instead.",
            ));
        }
        let watched = |link: &PullRequestLink| link.watch.as_ref().is_some_and(Option::is_some);
        let was_watching = before.is_some_and(watched);
        let mut result = json!({
            "host": target.key.host,
            "repository": target.key.repository,
            "number": target.key.number,
            "url": target.url,
            "watching": false,
            "wasWatching": was_watching,
        });
        // A watch on an ended pull request could only report that it ended, so
        // that is reported now.
        let ended = |mut result: Value, state: &str| {
            result["state"] = state.into();
            result["next"] = format!(
                "This PR is already {state}, so there is nothing to watch. Report that and end your turn."
            )
            .into();
            result
        };
        // A closed snapshot still gets a read, since it may have reopened.
        let merged = before
            .and_then(|link| link.snapshot.as_ref())
            .is_some_and(|snapshot| snapshot.state == PullRequestState::Merged);
        if watching && merged {
            return Ok(ended(result, "merged"));
        }
        let mut checks_state = None;
        let mut checks_pending = None;
        let mut early = None;
        if watching && !was_watching {
            let actions = self
                .actions
                .get()
                .ok_or_else(|| unavailable("no pull request service"))?;
            let asked = json!({
                "projectId": thread.project_id,
                "host": target.key.host,
                "repository": target.key.repository,
                "number": target.key.number,
                "allowStale": false,
            });
            match actions.pull_requests("summary", asked.clone()).await {
                Ok(read) => {
                    if let Some(state @ ("merged" | "closed")) = read["state"].as_str() {
                        return Ok(ended(result, state));
                    }
                    checks_pending = Some(read["checksState"] == "pending");
                    checks_state = read["checksState"].as_str().map(str::to_owned);
                    if matches!(checks_state.as_deref(), None | Some("passing")) {
                        let detail = actions.pull_requests(WATCHED_DETAIL, asked).await;
                        early = not_begun(detail, checks_state.is_some());
                    }
                    if let Some(early) = &early {
                        checks_pending = Some(early.pending);
                        checks_state = early.state.map(str::to_owned);
                    }
                }
                // Host and transport errors can recover while the watch is on.
                Err(error) if error["_tag"] == "PullRequestOperationError" => {}
                Err(error) => {
                    return Err(failure("PullRequestUnavailableError", &message_of(&error)));
                }
            }
        }
        let uuid = self.services.env.get().uuids.v4();
        let mut command = json!({
            "type": "thread.pull-request.watch",
            "commandId": format!("server:mcp-pr-watch:{}:{uuid}", thread.id),
            "threadId": thread.id,
            "host": key.host,
            "repository": key.repository,
            "number": key.number,
            "watching": watching,
        });
        if watching {
            command["link"] = json!({ "url": target.url, "source": "agent" });
            if let Some(until) = input.get("until") {
                command["until"] = until.clone();
            }
            // A stop that comes after this look ends another watch than this.
            let seen = before
                .and_then(|link| link.ended_watch.as_ref()?.as_ref())
                .map(|watch| watch.started_at.as_str());
            command["expectedEndedWatch"] = json!(seen);
            if let Some(pending) = checks_pending {
                command["checksPending"] = pending.into();
            }
        }
        self.services
            .dispatch(calling, command)
            .await
            .map_err(|_| failed())?;
        let after = self.services.reads()?.find_thread(&thread.id).await;
        let after = after.map_err(unavailable)?.ok_or_else(failed)?;
        let now = pull_request_links(&after);
        result["watching"] = now
            .iter()
            .any(|link| {
                link.source != Source::StackDismissed && key_of(link) == key && watched(link)
            })
            .into();
        let snoozed = after.snoozed_until.flatten().filter(|until| {
            !watching && until.epoch_millis() > self.services.env.get().clock.now_millis()
        });
        if let Some(state) = checks_state {
            if state == "passing" {
                result["next"] = "Checks already pass on this head, so no wake will come for them. Act on that now; the watch still wakes you on later changes.".into();
            }
            result["checksState"] = state.into();
        }
        if let Some(early) = early {
            result["next"] = early.next.into();
        }
        if let Some(until) = snoozed {
            if result.get("next").is_none() {
                result["next"] = format!(
                    "This thread stays snoozed until {until}, so it is not back in the user's inbox. If you hand the work back, say the thread is snoozed rather than in their inbox."
                )
                .into();
            }
            result["snoozedUntil"] = until.to_string().into();
        }
        Ok(result)
    }

    async fn run(
        &self,
        caller: &Arc<Caller>,
        input: &Map<String, Value>,
    ) -> Result<Value, ToolError> {
        let writes = !matches!(self.which, Which::List);
        let (calling, thread) = self.thread(caller, input, writes).await?;
        let links = pull_request_links(&thread);
        let child = thread.lineage.relationship_to_parent == Some(Relationship::Subagent);
        let Some(calling) = calling else {
            return Ok(listed(&links, input));
        };
        match self.which {
            Which::List => Ok(listed(&links, input)),
            Which::Watch => self.set_watching(&calling, &thread, input, true).await,
            Which::Unwatch => self.set_watching(&calling, &thread, input, false).await,
            Which::Link => {
                let project = self.project_of(&thread).await?;
                let target = resolve(input, project.as_ref())?;
                let already = is_linked(&links, &target.key);
                match already {
                    true => self.read_again(&thread, &target.key).await,
                    false => self.link_to(&calling, &thread, &target).await?,
                }
                let mut result = json!({
                    "host": target.key.host,
                    "repository": target.key.repository,
                    "number": target.key.number,
                    "url": target.url,
                    "alreadyLinked": already,
                });
                if child {
                    result["next"] = CHILD_REPORT.into();
                }
                Ok(result)
            }
            Which::LinkMany => {
                let urls = input.get("urls").and_then(Value::as_array);
                let mut targets: Vec<Target> = Vec::new();
                let mut invalid = Vec::new();
                for url in urls.into_iter().flatten().filter_map(Value::as_str) {
                    let url = js::trim(url);
                    let one = Map::from_iter([("url".to_owned(), url.into())]);
                    match resolve(&one, None) {
                        Ok(target) if targets.iter().any(|seen| seen.key == target.key) => {}
                        Ok(target) => targets.push(target),
                        Err(_) => invalid.push(url),
                    }
                }
                let (linked, fresh): (Vec<&Target>, Vec<&Target>) = targets
                    .iter()
                    .partition(|target| is_linked(&links, &target.key));
                for target in &fresh {
                    self.link_to(&calling, &thread, target).await?;
                }
                for target in &linked {
                    self.read_again(&thread, &target.key).await;
                }
                let mut result = json!({
                    "linked": by_repository(&fresh),
                    "alreadyLinked": by_repository(&linked),
                    "linkedCount": targets.len(),
                });
                if !invalid.is_empty() {
                    result["invalidUrls"] = invalid.into();
                }
                if child {
                    result["next"] = CHILD_REPORT.into();
                }
                Ok(result)
            }
            Which::Unlink => {
                let project = self.project_of(&thread).await?;
                let target = resolve(input, project.as_ref())?;
                let was = is_linked(&links, &target.key);
                if was {
                    self.unlink_from(&calling, &thread, &target.key).await?;
                }
                Ok(json!({
                    "host": target.key.host,
                    "repository": target.key.repository,
                    "number": target.key.number,
                    "wasLinked": was,
                }))
            }
            Which::UnlinkMany => {
                let states = asked_states(input);
                let seen = visible(&links);
                let matching: Vec<(PullRequestKey, &str)> = seen
                    .iter()
                    .filter_map(|link| {
                        let state = state_name(link.snapshot.as_ref()?.state);
                        states.contains(&state).then(|| (key_of(link), state))
                    })
                    .collect();
                for (key, _) in &matching {
                    self.unlink_from(&calling, &thread, key).await?;
                }
                let rows = matching.iter().map(|(key, state)| {
                    let group = (key.host.clone(), key.repository.clone(), *state);
                    (group, key.number)
                });
                let unlinked: Vec<Value> = grouped(rows.collect())
                    .into_iter()
                    .map(|((host, repository, state), numbers)| {
                        json!({
                            "host": host, "repository": repository,
                            "state": state, "numbers": numbers,
                        })
                    })
                    .collect();
                Ok(json!({
                    "unlinked": unlinked,
                    "unlinkedCount": matching.len(),
                    "remaining": seen.len() - matching.len(),
                }))
            }
        }
    }
}

#[async_trait]
impl Tool for PullRequestTool {
    fn is_available(&self) -> bool {
        !matches!(self.which, Which::Watch | Which::Unwatch) || self.actions.get().is_some()
    }

    async fn call(&self, call: ToolCall) -> Result<ToolOutput, ToolError> {
        let name = match self.which {
            Which::Link => "link_pull_request",
            Which::LinkMany => "link_pull_requests",
            Which::Unlink => "unlink_pull_request",
            Which::UnlinkMany => "unlink_pull_requests",
            Which::List => "list_thread_pull_requests",
            Which::Watch => "watch_pull_request",
            Which::Unwatch => "unwatch_pull_request",
        };
        let result = self.run(&call.caller, &call.arguments).await?;
        Ok(output(name, &result))
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::{ToolError, resolve};

    #[test]
    fn a_pull_request_on_origin_is_named_by_its_page() {
        let named = |input: Value| {
            let target = resolve(input.as_object().unwrap(), None).ok().unwrap();
            (target.key.host, target.key.repository, target.url)
        };
        let page = "https://cursor.com/codebase/acme/web/pull/4";
        let host = json!({ "host": "origin.cursor.com", "repository": "Acme/Web", "number": 4 });
        let wanted = (
            "origin.cursor.com".to_owned(),
            "acme/web".to_owned(),
            page.to_owned(),
        );
        assert_eq!(named(host), wanted);
        assert_eq!(named(json!({ "url": page })), wanted);
    }

    #[test]
    fn a_number_names_the_pull_request_upstream_says_it_does() {
        let cases: Vec<Value> =
            serde_json::from_str(include_str!("../../tests/fixtures/pull_request_urls.json"))
                .unwrap();
        for case in cases {
            let at = "2026-01-01T00:00:00.000Z";
            let project = serde_json::from_value(json!({
                "id": "project-1", "title": "web", "workspaceRoot": "/work/project",
                "repositoryIdentity": case["repositoryIdentity"], "defaultModelSelection": null,
                "scripts": [], "createdAt": at, "updatedAt": at,
            }))
            .unwrap();
            let target = resolve(case["input"].as_object().unwrap(), Some(&project));
            let answer = match target {
                Ok(target) => json!({
                    "host": target.key.host, "repository": target.key.repository,
                    "number": target.key.number, "url": target.url,
                }),
                Err(error) => match ToolError::from(error) {
                    ToolError::Failure { tag, .. } => json!({ "error": tag }),
                    other => panic!("{other:?}"),
                },
            };
            let remote = &case["repositoryIdentity"]["locator"]["remoteUrl"];
            assert_eq!(answer, case["answer"], "{remote} {}", case["input"]);
        }
    }
}
