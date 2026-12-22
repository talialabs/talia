//! Where a local branch's commits are published: the remote, the branch name
//! there and the owner a pull request of it would name
//! (`resolveBranchHeadContext` and the functions around it, `GitManager.ts`).

use talia_contracts_rpc::SourceControlProviderInfo;

use super::repo::Repo;
use crate::github::HeadPullRequest;
use crate::remote;
use crate::repository::{self, Locator};

/// A branch as a lookup asks about it.
#[derive(Debug, Clone, Copy)]
pub(super) struct Query<'a> {
    pub branch: &'a str,
    pub upstream_ref: Option<&'a str>,
    pub default_branch: Option<&'a str>,
    /// Read as the branch's remote in place of its configuration.
    pub remote_name: Option<&'a str>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct HeadContext {
    pub local_branch: String,
    pub head_branch: String,
    pub head_selectors: Vec<String>,
    pub remote_name: Option<String>,
    pub head_remote_key: Option<String>,
    pub head_repository: Option<String>,
    pub head_owner: Option<String>,
    pub is_cross_repository: bool,
}

#[derive(Debug, Default)]
struct RemoteRepository {
    url: Option<String>,
    key: Option<String>,
    name_with_owner: Option<String>,
    owner: Option<String>,
}

/// The forge a folder's requests go to (`selectProviderContext`).
#[derive(Debug, Clone)]
pub(super) struct Forge {
    pub kind: String,
    pub base_url: String,
    pub remote_url: String,
}

pub(super) fn kind_of(info: &SourceControlProviderInfo) -> String {
    let kind = serde_json::to_value(&info.kind).unwrap_or_default();
    kind.as_str().unwrap_or_default().to_owned()
}

pub(super) fn forge_of(remote_url: &str) -> Option<Forge> {
    let info = talia_vcs::recognize_remote(remote_url)?;
    Some(Forge {
        kind: kind_of(&info),
        base_url: info.base_url,
        remote_url: remote_url.to_owned(),
    })
}

fn owner_of(name_with_owner: Option<&str>) -> Option<String> {
    let first = talia_prims::js::trim(name_with_owner?).split('/').next()?;
    let first = talia_prims::js::trim(first);
    (!first.is_empty()).then(|| first.to_owned())
}

/// The names `gh pr checkout` in a worktree gives the branch of a fork.
pub(super) fn is_pull_request_worktree_branch(branch: &str) -> bool {
    let Some(rest) = branch
        .strip_prefix("t3code/pr-")
        .or_else(|| branch.strip_prefix("t3code-pr-"))
    else {
        return false;
    };
    let after = rest.trim_start_matches(|c: char| c.is_ascii_digit());
    after.len() < rest.len() && after.starts_with(['/', '-'])
}

/// A differently named upstream is a base, not where the branch is published.
fn is_alias_of_upstream_head(branch: &str, upstream_branch: &str, upstream_ref: &str) -> bool {
    branch == upstream_branch
        || (branch.ends_with(&format!("/{upstream_branch}"))
            && upstream_ref.ends_with(&format!("/{branch}")))
}

/// `extractBranchNameFromRemoteRef`.
fn branch_of_remote_ref<'a>(reference: &'a str, remote: Option<&str>) -> &'a str {
    let mut normalized = reference.trim_ascii();
    while let Some(rest) = normalized.strip_prefix("refs/remotes/") {
        normalized = rest.trim_ascii();
    }
    if let Some(remote) = remote
        && let Some(branch) = normalized
            .strip_prefix(remote)
            .and_then(|rest| rest.strip_prefix('/'))
        && !branch.is_empty()
    {
        return branch;
    }
    normalized
        .split_once('/')
        .map_or(normalized, |(_, branch)| branch)
}

async fn remote_repository(repo: &Repo<'_>, name: Option<&str>) -> RemoteRepository {
    let Some(name) = name.filter(|name| !name.is_empty()) else {
        return RemoteRepository::default();
    };
    let url = repo.remote_url(name).await;
    let trimmed = url.as_deref().map(talia_prims::js::trim);
    let name_with_owner = trimmed
        .filter(|url| !url.is_empty())
        .and_then(remote::path_from_url);
    RemoteRepository {
        key: url.as_deref().map(remote::normalize_url),
        owner: owner_of(name_with_owner.as_deref()),
        name_with_owner,
        url,
    }
}

/// Whether pull requests of a branch published to this remote are opened in
/// its own repository (`targetsRemote`, `createsChangeRequestsIn`).
async fn targets_remote(repo: &Repo<'_>, remote: &RemoteRepository) -> bool {
    let Some(forge) = remote.url.as_deref().and_then(forge_of) else {
        return true;
    };
    if forge.kind != "github" {
        return true;
    }
    let host = url::Url::parse(&forge.base_url).ok().and_then(|url| {
        let host = url.host_str()?.to_owned();
        Some(match url.port() {
            Some(port) => format!("{host}:{port}"),
            None => host,
        })
    });
    let target = remote.name_with_owner.as_deref().map(str::to_lowercase);
    let from_environment = repo
        .env("GH_REPO")
        .and_then(|selector| repository::parse_selector(&selector, host.as_deref().unwrap_or("")));
    if let Some(named) = from_environment {
        let (Some(host), Some(target)) = (host.as_deref(), target.as_deref()) else {
            return false;
        };
        if host != named.host {
            return false;
        }
        let selected = named.name_with_owner().to_lowercase();
        return selected == target || repo.ids.same(host, &selected, target).await;
    }
    let (listing, resolved) = repo.resolution_inputs().await;
    let (_, locator) = repository::resolve(
        &listing,
        &resolved,
        host.as_deref(),
        host.as_deref().unwrap_or("github.com"),
    );
    match locator {
        Some(locator) => Some(locator.name_with_owner().to_lowercase()) == target,
        None => true,
    }
}

pub(super) async fn resolve_head(repo: &Repo<'_>, query: Query<'_>) -> HeadContext {
    let branch = query.branch;
    let branch_remote = match query.remote_name {
        Some(name) => Some(name.to_owned()),
        None => repo.config(&format!("branch.{branch}.remote")).await,
    };
    // A branch remote of "." tracks another local branch, which no pull request
    // can have as its head.
    let remote_name = branch_remote.clone().filter(|name| name != ".");
    let from_upstream = match query.upstream_ref {
        Some(upstream) if branch_remote.as_deref() != Some(".") => {
            branch_of_remote_ref(upstream, remote_name.as_deref())
        }
        _ => "",
    };
    let head_branch = match from_upstream.is_empty() {
        true => branch,
        false => from_upstream,
    }
    .to_owned();
    let probe_local = from_upstream.is_empty() || head_branch == branch;

    let head = remote_repository(repo, remote_name.as_deref()).await;
    let origin_is_head = remote_name.as_deref() == Some("origin");
    let other;
    let origin = match origin_is_head {
        true => &head,
        false => {
            other = remote_repository(repo, Some("origin")).await;
            &other
        }
    };
    let named_other = remote_name.as_deref().is_some_and(|name| name != "origin");
    // With no origin, the only remote is where pull requests are opened unless
    // the host's own configuration names another repository.
    let is_only_remote = named_other
        && origin.key.is_none()
        && repo.remotes().await.len() == 1
        && targets_remote(repo, &head).await;
    let is_foreign = named_other && !is_only_remote;
    let is_cross = match (&head.name_with_owner, &origin.name_with_owner) {
        (Some(head), Some(origin)) => head.to_lowercase() != origin.to_lowercase(),
        _ => is_foreign && head.name_with_owner.is_some(),
    }
    // A fork as origin, with pull requests going to another remote.
    || (remote_name.is_some()
        && !is_only_remote
        && head.name_with_owner.is_some()
        && !targets_remote(repo, &head).await);

    let owner_selector = head
        .owner
        .as_ref()
        .filter(|_| !head_branch.is_empty())
        .map(|owner| format!("{owner}:{head_branch}"));
    let alias_selector = remote_name
        .as_ref()
        .filter(|name| !name.is_empty() && !head_branch.is_empty())
        .map(|name| format!("{name}:{head_branch}"));
    let remote_selectors = [
        owner_selector.clone(),
        alias_selector.filter(|alias| Some(alias) != owner_selector.as_ref()),
    ];
    let mut selectors: Vec<String> = Vec::new();
    let mut append = |selector: Option<&str>| {
        let selector = talia_prims::js::trim(selector.unwrap_or_default());
        if !selector.is_empty() && !selectors.iter().any(|known| known == selector) {
            selectors.push(selector.to_owned());
        }
    };
    if is_cross {
        remote_selectors.iter().for_each(|s| append(s.as_deref()));
    }
    if probe_local {
        append(Some(branch));
    }
    append(Some(head_branch.as_str()).filter(|head| *head != branch));
    if !is_cross && is_foreign {
        remote_selectors.iter().for_each(|s| append(s.as_deref()));
    }

    HeadContext {
        local_branch: branch.to_owned(),
        head_branch,
        head_selectors: selectors,
        head_remote_key: head
            .key
            .clone()
            .or_else(|| remote_name.is_none().then(|| origin.key.clone()).flatten()),
        remote_name,
        head_repository: head.name_with_owner.clone(),
        head_owner: head.owner.clone(),
        is_cross_repository: is_cross,
    }
}

/// The remote with a tracking branch of this name: the preferred one, then
/// `origin`, then the first.
async fn remote_tracking(repo: &Repo<'_>, branch: &str, preferred: Option<&str>) -> Option<String> {
    if branch.is_empty() {
        return None;
    }
    let remotes = repo.remotes().await;
    if remotes.is_empty() {
        return None;
    }
    let patterns = remotes
        .iter()
        .map(|name| format!("refs/remotes/{name}/{branch}"));
    let listed = repo
        .output(
            ["for-each-ref".to_owned(), "--format=%(refname)".to_owned()]
                .into_iter()
                .chain(patterns),
        )
        .await?;
    let refs: Vec<&str> = listed.lines().map(str::trim_ascii).collect();
    let matching: Vec<&String> = remotes
        .iter()
        .filter(|name| refs.contains(&format!("refs/remotes/{name}/{branch}").as_str()))
        .collect();
    let has = |wanted: &str| matching.iter().any(|name| *name == wanted);
    match preferred {
        Some(preferred) if has(preferred) => Some(preferred.to_owned()),
        _ if has("origin") => Some("origin".to_owned()),
        _ => matching.first().map(|name| (*name).clone()),
    }
}

/// The one remote whose branch of this name is this branch, or behind it.
async fn published_remote(repo: &Repo<'_>, branch: &str) -> Option<String> {
    let local = format!("refs/heads/{branch}");
    let remotes = repo.remotes().await;
    if remotes.is_empty() {
        return None;
    }
    let listed = repo
        .output(
            [
                "for-each-ref".to_owned(),
                "--format=%(refname)%00%(objectname)".to_owned(),
                local.clone(),
            ]
            .into_iter()
            .chain(
                remotes
                    .iter()
                    .map(|name| format!("refs/remotes/{name}/{branch}")),
            ),
        )
        .await?;
    let refs: Vec<(&str, &str)> = listed
        .lines()
        .filter_map(|line| line.trim_ascii().split_once('\0'))
        .collect();
    let oid = |name: &str| refs.iter().find(|(r, _)| *r == name).map(|(_, oid)| *oid);
    let local_oid = oid(&local)?;
    let tracked: Vec<(&String, &str)> = remotes
        .iter()
        .filter_map(|name| Some((name, oid(&format!("refs/remotes/{name}/{branch}"))?)))
        .collect();
    let exact: Vec<&String> = tracked
        .iter()
        .filter(|(_, oid)| *oid == local_oid)
        .map(|(name, _)| *name)
        .collect();
    let found = match exact.as_slice() {
        [one] => *one,
        [] => {
            let mut ancestors = Vec::new();
            for (name, oid) in &tracked {
                // A failed probe must not leave another fork as the only one.
                if repo.is_ancestor(oid, local_oid).await? {
                    ancestors.push(*name);
                }
            }
            match ancestors.as_slice() {
                [one] => *one,
                _ => return None,
            }
        }
        _ => return None,
    };
    repo.remote_url(found).await.map(|_| found.clone())
}

/// The head to ask about, and whether to ask at all
/// (`resolveLookupHeadContext`).
pub(super) async fn lookup_head(repo: &Repo<'_>, query: Query<'_>) -> (HeadContext, bool) {
    let context = resolve_head(repo, query).await;
    let branch = query.branch;
    // `git worktree add` can set the branch's base as its upstream, which is
    // not where it is published.
    if (query.upstream_ref.is_none() || context.remote_name.is_none())
        && let Some(remote) = published_remote(repo, branch).await
        && Some(&remote) != context.remote_name.as_ref()
    {
        let again = Query {
            upstream_ref: None,
            remote_name: Some(&remote),
            ..query
        };
        return (resolve_head(repo, again).await, true);
    }
    // A fork's default branch can be the head of a pull request. When the fork
    // is origin, new branches start there, so only a branch made for a pull
    // request takes it as its head.
    let tracks_fork_head = context.is_cross_repository
        && (context.remote_name.as_deref() != Some("origin")
            || is_pull_request_worktree_branch(branch));
    if context.head_branch == branch || tracks_fork_head {
        return (context, true);
    }
    // A push publishes a branch under its own name, so a differently named
    // upstream is the base it was cut from.
    let head = context.head_branch.as_str();
    let upstream_is_own = is_pull_request_worktree_branch(branch)
        || is_alias_of_upstream_head(branch, head, query.upstream_ref.unwrap_or_default());
    let is_base = !upstream_is_own
        || Some(head) == query.default_branch
        || (query.default_branch.is_none() && (head == "main" || head == "master"))
        || Some(head) == repo.branch_base(branch).await.as_deref();
    if !is_base {
        return (context, true);
    }
    let Some(remote) = remote_tracking(repo, branch, context.remote_name.as_deref()).await else {
        return (context, false);
    };
    let own = Query {
        upstream_ref: None,
        remote_name: Some(&remote),
        ..query
    };
    (resolve_head(repo, own).await, true)
}

/// A local branch that no remote has, in a clone that tracks remote branches.
pub(super) async fn is_unpublished(repo: &Repo<'_>, context: &HeadContext) -> bool {
    if context.head_branch.is_empty() {
        return false;
    }
    let local = &context.local_branch;
    let remote = repo.config(&format!("branch.{local}.remote")).await;
    let merge = repo.config(&format!("branch.{local}.merge")).await;
    if remote.is_some_and(|remote| remote != ".") && merge.is_some() {
        return false;
    }
    let any = repo
        .output(
            [
                "for-each-ref",
                "--count=1",
                "--format=%(refname)",
                "refs/remotes",
            ]
            .map(str::to_owned),
        )
        .await;
    any.is_some_and(|any| !any.trim().is_empty())
        && remote_tracking(repo, &context.head_branch, None)
            .await
            .is_none()
}

/// Whether a listed pull request is this branch's
/// (`matchesBranchHeadContext`).
pub(super) fn matches(found: &HeadPullRequest, context: &HeadContext) -> bool {
    if found.head_ref != context.head_branch {
        return false;
    }
    let lower = |value: Option<&str>| {
        let value = talia_prims::js::trim(value.unwrap_or_default());
        (!value.is_empty()).then(|| value.to_lowercase())
    };
    let identity = |repository: Option<&str>, owner: Option<&str>| {
        let repository = lower(repository);
        let owner =
            lower(owner).or_else(|| owner_of(repository.as_deref()).map(|o| o.to_lowercase()));
        (repository, owner)
    };
    let (expected_repository, expected_owner) = identity(
        context.head_repository.as_deref(),
        context.head_owner.as_deref(),
    );
    let (repository, owner) = identity(
        found.head_repository.as_deref(),
        found.head_owner.as_deref(),
    );
    // A same-repository head is where the host listed it from; the remote URL
    // may still carry the repository's name from before a rename.
    let same_repository = !context.is_cross_repository && found.is_cross_repository == Some(false);
    if expected_repository.is_some()
        && repository.is_some()
        && !same_repository
        && expected_repository != repository
    {
        return false;
    }
    if expected_owner.is_some() && owner.is_some() && expected_owner != owner {
        return false;
    }
    let expected = expected_repository.is_some() || expected_owner.is_some();
    let named = repository.is_some() || owner.is_some();
    if context.is_cross_repository {
        return found.is_cross_repository != Some(false) && (!expected || named);
    }
    found.is_cross_repository != Some(true) || (expected && named)
}

/// The repository a listing for this folder asks (`resolveRepository`).
pub(super) async fn listing_repository(repo: &Repo<'_>, forge: &Forge) -> Option<Locator> {
    let hint = url::Url::parse(&forge.base_url).ok().and_then(|url| {
        let host = url.host_str()?.to_owned();
        Some(match url.port() {
            Some(port) => format!("{host}:{port}"),
            None => host,
        })
    });
    let default_host = hint
        .clone()
        .or_else(|| repo.env("GH_HOST"))
        .unwrap_or_else(|| "github.com".to_owned())
        .to_lowercase();
    if let Some(named) = repo
        .env("GH_REPO")
        .map(|selector| talia_prims::js::trim(&selector).to_owned())
        .filter(|selector| !selector.is_empty())
        .and_then(|selector| repository::parse_selector(&selector, &default_host))
    {
        return Some(named);
    }
    let (listing, resolved) = repo.resolution_inputs().await;
    let (host, locator) = repository::resolve(&listing, &resolved, hint.as_deref(), &default_host);
    locator.or_else(|| {
        let normalized = remote::normalize_url(&forge.remote_url);
        let (_, path) = normalized.split_once('/')?;
        repository::parse_selector(&format!("{host}/{path}"), &host)
    })
}
