//! `GitCafe` for the branch lookup, a pull request somebody named, its checkout
//! and opening one (`GitCafeSourceControlProvider.ts`). The `cafe` CLI is not
//! run: the API says what to fetch, and git does.

use std::path::Path;
use std::sync::Arc;

use serde::Deserialize;
use serde_json::{Value, json};
use talia_contracts::{GitRefName, NonBlankString};
use talia_contracts_rpc::VcsSwitchRefInput;
use talia_git::GitDriver;
use talia_kernel::{CloneUrls, ForgeFailure, NamedPullRequest};
use talia_prims::js::trim;
use url::Url;

use super::head::forge_of;
use super::repo::Repo;
use super::tanstack::plain;
use super::{BranchLookup, HeadPullRequest, Wanted};
use crate::gitcafe::{GitCafe, pull_path, query, repository_path, unreadable};
use crate::gitcafe_repository::{
    self as at, HOST, NAMED, Target, named, not_found, nullable, read, trimmed,
};
use crate::github::State;
use crate::hosted::{Api, ApiError, HostReason};
use crate::remote;

pub(crate) const KIND: &str = "gitcafe";
const UNREAD_REMOTE: &str = "Could not read the GitCafe remote.";
const NO_REMOTE: &str = "No GitCafe repository remote was found.";
const NOT_A_PULL: &str = "A GitCafe pull request is a number or a git.cafe pull request URL.";
const NOT_CHECKED_OUT: &str = "Could not check out the GitCafe pull request.";
const NO_SOURCE: &str = "GitCafe did not name the pull request's source repository.";
const UNCLEAR: &str = "GitCafe gave no clear answer. The pull request may have been opened; look \
     on GitCafe before trying again.";
const CHECKOUT: &str = "checkoutChangeRequest";
/// The most pages of one branch's pull requests that are read. Upstream reads
/// on for as long as the host names a next one.
const MAX_PAGES: usize = 10;

fn refused(operation: &'static str, reference: Option<&str>, detail: &str) -> ForgeFailure {
    ForgeFailure {
        operation,
        reference: reference.map(str::to_owned),
        detail: detail.to_owned(),
        reason: None,
        cause: None,
    }
}

/// What upstream reads one pull request under, for a list and a checkout too.
const ONE: &str = "getChangeRequest";

/// The host, or what it answered, is why.
fn answered(
    operation: &'static str,
    reference: Option<&str>,
    host: &str,
    error: &ApiError,
) -> ForgeFailure {
    let detail = &error.detail;
    let message = format!("GitCafe {operation} failed on {host}: {detail}");
    ForgeFailure {
        cause: Some(("GitCafeApiError", message)),
        ..refused(operation, reference, detail)
    }
}

/// A git step of a checkout failed. What git said stays in the log.
fn not_checked_out(reference: &str, error: &talia_git::Error) -> ForgeFailure {
    tracing::warn!(%error, "could not check out a GitCafe pull request");
    refused(CHECKOUT, Some(reference), NOT_CHECKED_OUT)
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Stated {
    Open,
    Closed,
    Merged,
}

/// A pull request as a list names it.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Row {
    number: u64,
    #[serde(deserialize_with = "trimmed")]
    title: String,
    state: Stated,
    draft: bool,
    #[serde(deserialize_with = "trimmed")]
    source_branch: String,
    #[serde(deserialize_with = "named")]
    target_branch: String,
    #[serde(default)]
    head_oid: Option<String>,
    #[serde(deserialize_with = "nullable")]
    updated_at: Option<String>,
}

#[derive(Deserialize)]
struct Rows {
    items: Vec<Row>,
    #[serde(deserialize_with = "nullable")]
    next: Option<String>,
}

#[derive(Deserialize)]
struct SourceRepository {
    #[serde(deserialize_with = "trimmed")]
    owner: String,
    #[serde(deserialize_with = "trimmed")]
    name: String,
}

/// A pull request read by itself, which alone says whether it is a fork's.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Pull {
    #[serde(flatten)]
    row: Row,
    #[serde(deserialize_with = "nullable")]
    source_repo: Option<SourceRepository>,
    #[serde(deserialize_with = "nullable")]
    closed_at: Option<String>,
    #[serde(deserialize_with = "nullable")]
    merged_at: Option<String>,
}

/// A pull request of `at`'s as the callers have it.
fn record(pull: Pull, at: &Target) -> Result<HeadPullRequest, ApiError> {
    let Pull {
        row,
        source_repo,
        closed_at,
        merged_at,
    } = pull;
    let updated_at = row.updated_at.map(|at| at.parse::<jiff::Timestamp>());
    let updated_at = updated_at.transpose().map_err(|_| unreadable())?;
    let number = i64::try_from(row.number).ok().filter(|number| *number > 0);
    let owner = at.repository.split('/').next().map(str::to_owned);
    Ok(HeadPullRequest {
        number: number.ok_or_else(unreadable)?,
        url: at.pull_url(row.number),
        title: row.title,
        base_ref: row.target_branch,
        head_ref: row.source_branch,
        head_sha: row.head_oid.filter(|oid| !oid.is_empty()),
        state: match row.state {
            Stated::Open => State::Open,
            Stated::Closed => State::Closed,
            Stated::Merged => State::Merged,
        },
        is_draft: row.draft,
        updated_at: updated_at.map(|at| at.as_millisecond()),
        closed_at,
        merged_at,
        is_cross_repository: Some(source_repo.is_some()),
        head_owner: match &source_repo {
            Some(source) => Some(source.owner.clone()),
            None => owner,
        },
        head_repository: Some(match source_repo {
            Some(source) => format!("{}/{}", source.owner, source.name),
            None => at.repository.clone(),
        }),
    })
}

/// The pull request of `at` with that number, read by itself.
async fn pull_of(api: &Arc<Api>, at: &Target, number: u64) -> Result<HeadPullRequest, ApiError> {
    let path = pull_path(&at.repository, number)?;
    let answer = GitCafe::new(Arc::clone(api)).get(at.host, &path).await?;
    record(read(answer)?, at)
}

/// `#12` or `12`.
fn number_of(reference: &str) -> Option<u64> {
    let text = trim(reference);
    let text = text.strip_prefix('#').unwrap_or(text);
    let digits = text.bytes().all(|byte| byte.is_ascii_digit());
    (digits && !text.starts_with('0'))
        .then(|| text.parse().ok())
        .flatten()
}

/// The repository somebody `named`, on the host of the remote at `url` unless
/// the name says its own (`resolveTarget`).
fn resolve(named: &str, url: Option<&str>) -> Option<Target> {
    at::of_remote(named).or_else(|| {
        let host = url
            .and_then(at::of_remote)
            .map_or(HOST, |remote| remote.host);
        let repository = at::path(named)?;
        Some(Target { host, repository })
    })
}

/// The address of the folder's primary remote.
async fn primary_url(git: &GitDriver, repo: &Repo<'_>) -> Option<String> {
    let name = git.primary_remote_name(repo.folder()).await.ok()?;
    repo.remote_url(&name).await
}

/// `lookupRepository` of the Add-project dialog, in a folder whose primary
/// remote is at `url`. A failure holds what the reader is told of it, if
/// anything.
pub(crate) async fn looked_up(
    api: &Arc<Api>,
    url: Option<&str>,
    asked: &str,
) -> Result<Target, Option<String>> {
    let target = resolve(asked, url).ok_or(None)?;
    match at::repository(api, &target).await {
        Ok(_) => Ok(target),
        Err(error) => {
            Err((error.reason == HostReason::NotFound).then(|| not_found(&target.repository)))
        }
    }
}

impl BranchLookup {
    /// The address of the remote the folder's requests are about.
    async fn cafe_url(&self, cwd: &str, repo: &Repo<'_>) -> Option<String> {
        match self.forge(cwd, repo, None).await {
            Some(forge) => Some(forge.remote_url),
            None => primary_url(&self.git, repo).await,
        }
    }

    /// The repository the folder's remote names, and what asks its host.
    async fn cafe_target(
        &self,
        cwd: &str,
        repo: &Repo<'_>,
    ) -> Result<(&Arc<Api>, Target), &'static str> {
        let api = self.hosted.as_ref().ok_or(NO_REMOTE)?;
        let url = self.cafe_url(cwd, repo).await.ok_or(UNREAD_REMOTE)?;
        Ok((api, at::of_remote(&url).ok_or(NO_REMOTE)?))
    }

    /// The pull requests of one head branch, the newest first, in the
    /// repository of the branch's own remote, at `url`.
    pub(super) async fn cafe_list(
        &self,
        url: &str,
        selector: &str,
        wanted: Wanted,
        limit: u32,
    ) -> Result<Vec<HeadPullRequest>, ForgeFailure> {
        const OPERATION: &str = "listChangeRequests";
        let selector = trim(selector);
        let target = self.hosted.as_ref().zip(at::of_remote(url));
        let (api, target) = target.ok_or_else(|| refused(OPERATION, Some(selector), NO_REMOTE))?;
        let host = target.host;
        let api_failed = move |error: ApiError| answered(OPERATION, Some(selector), host, &error);
        // `owner:branch` names the branch of a fork.
        let (owner, branch) = match selector.split_once(':') {
            Some((owner, branch))
                if !owner.is_empty()
                    && !owner.contains(|c: char| c == '/' || c.is_whitespace())
                    && !branch.is_empty() =>
            {
                (Some(owner), trim(branch))
            }
            _ => (None, selector),
        };
        let branches = Value::from(vec![branch]).to_string();
        let per_page = limit.min(100).to_string();
        let path = repository_path(&target.repository).map_err(api_failed)?;
        let client = GitCafe::new(Arc::clone(api));
        let mut found: Vec<HeadPullRequest> = Vec::new();
        let mut after: Option<String> = None;
        for _ in 0..MAX_PAGES {
            let mut params = vec![
                ("sourceBranches", branches.as_str()),
                ("limit", per_page.as_str()),
                ("sort", "newest"),
            ];
            if matches!(wanted, Wanted::Open) {
                params.push(("state", "open"));
            }
            if let Some(after) = &after {
                params.push(("after", after));
            }
            let asked = format!("{path}/pulls?{}", query(&params));
            let answer = client.get(target.host, &asked).await.map_err(api_failed)?;
            let page: Rows = read(answer).map_err(api_failed)?;
            let empty = page.items.is_empty();
            for row in page.items {
                if row.source_branch != branch || found.len() >= limit as usize {
                    continue;
                }
                // A row does not say whose fork it is from.
                let pull = pull_of(api, &target, row.number).await;
                let pull = pull
                    .map_err(|error| answered(ONE, Some(selector), host, &error))?;
                if owner.is_none_or(|owner| pull.head_owner.as_deref() == Some(owner)) {
                    found.push(pull);
                }
            }
            after = page
                .next
                .filter(|next| !empty && after.as_ref() != Some(next));
            if after.is_none() || found.len() >= limit as usize {
                break;
            }
        }
        Ok(found)
    }

    /// The pull request a number or a page's address means (`getPull`), refused
    /// as [`ONE`] whatever wanted it.
    async fn cafe_named(
        &self,
        cwd: &str,
        repo: &Repo<'_>,
        reference: &str,
    ) -> Result<(HeadPullRequest, Target), ForgeFailure> {
        let failed = |detail: &str| refused(ONE, Some(reference), detail);
        let api = self.hosted.as_ref().ok_or_else(|| failed(NO_REMOTE))?;
        let (target, number) = match at::of_pull_url(reference) {
            Some((Some(target), number)) => (target, number),
            _ => {
                let target = self.cafe_target(cwd, repo).await;
                let (_, target) = target.map_err(failed)?;
                let number = number_of(reference).ok_or_else(|| failed(NOT_A_PULL))?;
                (target, number)
            }
        };
        let pull = pull_of(api, &target, number).await;
        let host = target.host;
        let pull = pull.map_err(|error| answered(ONE, Some(reference), host, &error))?;
        Ok((pull, target))
    }

    /// Whether `GitCafe` is asked about `reference` in the checkout at `cwd`:
    /// its own page's address, or else, unless it is the page of another host
    /// that is known, what the checkout is on.
    pub(super) async fn of_a_cafe(&self, cwd: &str, repo: &Repo<'_>, reference: &str) -> bool {
        if self.hosted.is_none() {
            return false;
        }
        let url = Url::parse(trim(reference)).ok();
        if let Some(host) = url.as_ref().and_then(Url::host_str) {
            if at::host(host).is_some() {
                return true;
            }
            if forge_of(trim(reference)).is_some_and(|forge| forge.kind != "unknown") {
                return false;
            }
        }
        let forge = self.forge(cwd, repo, None).await;
        forge.is_some_and(|forge| forge.kind == KIND)
    }

    pub(super) async fn cafe_pull_request(
        &self,
        cwd: &str,
        repo: &Repo<'_>,
        reference: &str,
    ) -> Result<NamedPullRequest, ForgeFailure> {
        let (found, _) = self.cafe_named(cwd, repo, reference).await?;
        Ok(NamedPullRequest {
            number: found.number,
            title: found.title,
            url: found.url,
            base: found.base_ref,
            head: found.head_ref,
            state: found.state.text(),
            head_sha: found.head_sha,
            cross_repository: found.is_cross_repository.unwrap_or_default(),
            head_repository: found.head_repository,
            head_owner: found.head_owner,
        })
    }

    /// The branch a pull request of the checkout goes into unless another is
    /// named (`getDefaultBranch`).
    pub(super) async fn cafe_default_branch(
        &self,
        cwd: &str,
        repo: &Repo<'_>,
    ) -> Result<Option<String>, ForgeFailure> {
        const OPERATION: &str = "getDefaultBranch";
        let target = self.cafe_target(cwd, repo).await;
        let (api, target) = target.map_err(|detail| refused(OPERATION, None, detail))?;
        let found = at::repository(api, &target).await;
        let host = target.host;
        let found = found.map_err(|error| answered(OPERATION, None, host, &error))?;
        Ok(found.default_branch)
    }

    /// Opens a pull request, with one request that is not sent again. `GitCafe`
    /// is not told of a draft, as upstream does not tell it.
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn cafe_create(
        &self,
        cwd: &str,
        repo: &Repo<'_>,
        selector: &str,
        head_repository: Option<&str>,
        base: &str,
        title: &str,
        body: &str,
    ) -> Result<(), ForgeFailure> {
        const OPERATION: &str = "createChangeRequest";
        let target = self.cafe_target(cwd, repo).await;
        let (api, target) = target.map_err(|detail| refused(OPERATION, Some(selector), detail))?;
        let host = target.host;
        let api_failed = move |error: ApiError| answered(OPERATION, Some(selector), host, &error);
        let (owner, branch) = match selector.split_once(':') {
            Some((owner, branch)) => (Some(owner), branch),
            None => (None, selector),
        };
        let own = target.repository.split('/').nth(1).unwrap_or_default();
        let source = match (head_repository, owner) {
            (Some(head), _) => head.to_owned(),
            (None, Some(owner)) => format!("{owner}/{own}"),
            (None, None) => target.repository.clone(),
        };
        // The head is named by its repository's id.
        #[derive(Deserialize)]
        struct Id {
            #[serde(deserialize_with = "trimmed")]
            id: String,
        }
        #[derive(Deserialize)]
        struct Opened {
            number: u64,
        }
        let client = GitCafe::new(Arc::clone(api));
        let path = repository_path(&source).map_err(api_failed)?;
        let answer = client.get(target.host, &path).await.map_err(api_failed)?;
        let head: Id = read(answer).map_err(api_failed)?;
        let mut new = json!({ "repo": head.id, "source": branch, "target": base, "title": title });
        if !trim(body).is_empty() {
            new["description"] = Value::from(body);
        }
        let path = repository_path(&target.repository).map_err(api_failed)?;
        let sent = client
            .send(target.host, "POST", &format!("{path}/pulls"), Some(&new))
            .await;
        // Anything but its number leaves it open whether it was opened.
        let unsure = || refused(OPERATION, Some(selector), UNCLEAR);
        match sent {
            Ok(answer) => match read::<Opened>(answer) {
                Ok(opened) if opened.number > 0 => Ok(()),
                _ => Err(unsure()),
            },
            Err(error) if error.unclear => Err(unsure()),
            Err(error) => Err(api_failed(error)),
        }
    }

    /// `getRepositoryCloneUrls` of a repository named on `host`, one of
    /// `GitCafe`'s.
    pub(super) async fn cafe_clone_urls(
        &self,
        host: &str,
        repository: &str,
    ) -> Result<CloneUrls, ForgeFailure> {
        const OPERATION: &str = "getRepositoryCloneUrls";
        let api = self.hosted.as_ref();
        let api = api.ok_or_else(|| refused(OPERATION, None, NO_REMOTE))?;
        let on = format!("https://{host}/a/b");
        let target = resolve(repository, Some(&on));
        let target = target.ok_or_else(|| refused(OPERATION, None, NAMED))?;
        let found = at::repository(api, &target).await;
        let host = target.host;
        found.map_err(|error| answered(OPERATION, None, host, &error))?;
        Ok(CloneUrls {
            https: target.url(),
            ssh: target.ssh_url(),
        })
    }

    /// The checkout's remote of `source`, added when there is none.
    async fn cafe_source_remote(
        &self,
        cwd: &str,
        repo: &Repo<'_>,
        source: &Target,
        reference: &str,
    ) -> Result<String, ForgeFailure> {
        let folder = Path::new(cwd);
        let failed_git = |error: talia_git::Error| not_checked_out(reference, &error);
        let url = self.forge(cwd, repo, None).await;
        let url = url.map(|forge| forge.remote_url);
        if let Some(url) = &url
            && at::of_remote(url).as_ref() == Some(source)
        {
            let remotes = self.git.list_remotes(folder).await.map_err(failed_git)?;
            let found = remotes.into_iter().find(|remote| remote.url == *url);
            if let Some(found) = found {
                return Ok(found.name);
            }
        }
        // As the checkout reaches this host already, if it does: how another
        // host is reached says nothing about this one.
        let own = url.filter(|url| at::of_remote(url).is_some());
        let url = match own.as_deref().is_some_and(remote::is_ssh) {
            true => source.ssh_url(),
            false => format!("{}.git", source.url()),
        };
        self.git
            .ensure_remote(folder, "gitcafe", &url, &remote::normalize_url)
            .await
            .map_err(failed_git)
    }

    /// Checks the pull request's branch out in the folder itself
    /// (`checkoutChangeRequest`); a fork's as `pr-<n>/<branch>`.
    pub(super) async fn cafe_check_out(
        &self,
        cwd: &str,
        repo: &Repo<'_>,
        reference: &str,
    ) -> Result<(), ForgeFailure> {
        let folder = Path::new(cwd);
        let failed_git = |error: talia_git::Error| not_checked_out(reference, &error);
        let failed = |detail: &str| refused(CHECKOUT, Some(reference), detail);
        let (pull, target) = self.cafe_named(cwd, repo, reference).await?;
        let source = pull.head_repository.as_deref().and_then(at::path);
        let source = Target {
            host: target.host,
            repository: source.ok_or_else(|| failed(NO_SOURCE))?,
        };
        let head = pull.head_ref;
        let branch = match pull.is_cross_repository {
            Some(true) => format!("pr-{}/{head}", pull.number),
            _ => head.clone(),
        };
        if !plain(&head) {
            return Err(failed(NOT_CHECKED_OUT));
        }
        let remote = self
            .cafe_source_remote(cwd, repo, &source, reference)
            .await?;
        let held = self.git.list_local_branch_names(folder).await;
        let held = held.map_err(failed_git)?.contains(&branch);
        if held {
            self.git
                .fetch_tracking_branch(folder, &remote, &head)
                .await
                .map_err(failed_git)?;
        } else {
            self.git
                .fetch_into_local_branch(folder, &remote, &head, &branch)
                .await
                .map_err(failed_git)?;
            self.git
                .set_branch_upstream(folder, &branch, &remote, &head)
                .await
                .map_err(failed_git)?;
        }
        let (Ok(cwd), Ok(ref_name)) = (NonBlankString::new(cwd), GitRefName::new(&*branch)) else {
            return Err(failed(NOT_CHECKED_OUT));
        };
        self.git
            .switch_ref(&VcsSwitchRefInput { cwd, ref_name })
            .await
            .map_err(failed_git)?;
        if held {
            // The branch and its upstream are the user's: it is moved forward
            // to the pull request's head or not at all.
            let start = format!("refs/remotes/{remote}/{head}");
            let merge = ["merge", "--ff-only", "--quiet", &start];
            self.checkout_git(
                &folder.to_string_lossy(),
                "GitCafeSourceControlProvider.checkoutChangeRequest.sync",
                &merge,
            )
            .await
            .map_err(failed_git)?;
        }
        Ok(())
    }
}
