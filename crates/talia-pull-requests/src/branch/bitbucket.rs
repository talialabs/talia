//! Bitbucket for the branch lookup and for a pull request somebody named
//! (`listPullRequests`, `getPullRequest` and `checkoutPullRequest` of
//! `BitbucketApi`). It has no CLI: the API says what to fetch, and git does.

use std::path::Path;
use std::sync::LazyLock;

use futures_util::future::join;
use regex::Regex;
use serde_json::{Value, json};
use talia_contracts::{GitRefName, NonBlankString};
use talia_contracts_rpc::VcsSwitchRefInput;
use talia_git::sanitize_branch_fragment;
use talia_kernel::{CloneUrls, ForgeFailure, NamedPullRequest};
use talia_prims::DateTimeUtc;
use url::Url;

use super::head::{Forge, forge_of};
use super::repo::Repo;
use super::{BranchLookup, HeadPullRequest, Wanted};
use crate::bitbucket::{Bitbucket, BitbucketError};
use crate::bitbucket_page::{Pull, literal, pull, repository_path, trimmed};
use crate::github::Method;
use crate::github::State;
use crate::remote::{self, encode_component};

/// The name of a call, as a failure says it.
const LIST: &str = "listPullRequests";
const GET: &str = "getPullRequest";
const REPOSITORY: &str = "getRepository";
/// The largest page of a list.
const PAGE_LIMIT: u32 = 50;

static SCP: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^[^-@/\\:\s][^/\\:\s]*@[^@:/]+:(.+)$").ok());
static ID_IN_PATH: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(r"(?i)(?:pull-requests|pullrequests|pull-request|pull|pr)/([0-9]+)(?:[^0-9].*)?$")
        .ok()
});
static PULL_PATH: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^/([^/]+/[^/]+)/pull-requests/[0-9]+(?:/|$)").ok());

/// The last two segments of a repository's path.
fn slug(path: &str) -> Option<String> {
    let path = talia_prims::js::trim(path);
    let path = path.strip_suffix(".git").unwrap_or(path);
    let mut parts = path.rsplit('/').filter(|part| !part.is_empty());
    let (name, workspace) = (parts.next()?, parts.next()?);
    Some(format!("{workspace}/{name}"))
}

fn slug_of_remote(url: &str) -> Option<String> {
    let url = talia_prims::js::trim(url);
    if let Some(path) = SCP.as_ref().and_then(|scp| scp.captures(url)?.get(1)) {
        return slug(path.as_str());
    }
    slug(Url::parse(url).ok()?.path())
}

/// The host and repository of a pull request's address.
fn linked(reference: &str) -> Option<(String, String)> {
    let url = Url::parse(talia_prims::js::trim(reference)).ok()?;
    let host = url.host_str()?.to_lowercase();
    let bitbucket = host == "bitbucket.org"
        || host.ends_with(".bitbucket.org")
        || host.split('.').any(|label| label == "bitbucket");
    if !bitbucket || !matches!(url.scheme(), "http" | "https") {
        return None;
    }
    let path = PULL_PATH.as_ref()?.captures(url.path())?.get(1)?;
    Some((host, path.as_str().to_owned()))
}

/// `normalizeChangeRequestId`
fn id_of(reference: &str) -> &str {
    let trimmed = talia_prims::js::trim(reference);
    let trimmed = trimmed.strip_prefix('#').unwrap_or(trimmed);
    let found = ID_IN_PATH
        .as_ref()
        .and_then(|id| id.captures(trimmed)?.get(1));
    found.map_or(trimmed, |id| id.as_str())
}

/// Whether the API has the repositories of the forge's host.
fn served(api: &Bitbucket, forge: &Forge) -> bool {
    let host = Url::parse(&forge.base_url).ok();
    let host = host.as_ref().and_then(Url::host_str).unwrap_or_default();
    forge.kind == "bitbucket" && api.serves(host)
}

fn cross_repository(pull: &Pull) -> bool {
    matches!(
        (&pull.head_repository, &pull.base_repository),
        (Some(head), Some(base)) if head != base
    )
}

fn record(pull: Pull) -> Option<HeadPullRequest> {
    let cross = cross_repository(&pull);
    Some(HeadPullRequest {
        number: i64::try_from(pull.number).ok()?,
        title: talia_prims::js::trim(&pull.title).to_owned(),
        url: pull.url,
        base_ref: pull.base_branch,
        head_ref: pull.head_branch,
        head_sha: pull.head_sha,
        state: match pull.state {
            "merged" => State::Merged,
            "closed" => State::Closed,
            _ => State::Open,
        },
        is_draft: pull.is_draft,
        updated_at: DateTimeUtc::parse(&pull.updated_at).map(DateTimeUtc::millis),
        closed_at: None,
        merged_at: None,
        is_cross_repository: cross.then_some(true),
        head_repository: pull.head_repository,
        head_owner: pull.head_owner,
    })
}

/// The query of a branch's listing, as `URLSearchParams` writes it.
fn list_query(limit: u32, filter: &str, states: &[&str]) -> String {
    let mut query = url::form_urlencoded::Serializer::new(String::new());
    query.append_pair("pagelen", &limit.clamp(1, PAGE_LIMIT).to_string());
    query.append_pair("sort", "-updated_on");
    query.append_pair("q", filter);
    for state in states {
        query.append_pair("state", state);
    }
    query.finish()
}

fn read(raw: &Value, call: &'static str) -> Result<HeadPullRequest, BitbucketError> {
    let found = pull(raw).and_then(record);
    found.ok_or(BitbucketError::Unreadable(call))
}

/// The failure as the provider reports it: `detail` is what people read.
fn refused(
    operation: &'static str,
    reference: Option<&str>,
    detail: &str,
    call: &str,
    error: &BitbucketError,
) -> ForgeFailure {
    ForgeFailure {
        operation,
        reference: reference.map(str::to_owned),
        detail: detail.to_owned(),
        reason: None,
        cause: Some((
            error.tag(),
            format!("Bitbucket API failed in {call}: {error}"),
        )),
    }
}

/// A listing for the git actions failed.
pub(super) fn not_listed(selector: &str, error: &BitbucketError) -> ForgeFailure {
    refused(
        "listChangeRequests",
        Some(selector),
        "Failed to list change requests.",
        step("listPullRequests", error),
        error,
    )
}

/// A git step of a checkout failed. What git said stays in the log.
fn not_checked_out(reference: &str, error: &talia_git::Error) -> ForgeFailure {
    tracing::warn!(%error, "could not check out a Bitbucket pull request");
    ForgeFailure {
        operation: "checkoutChangeRequest",
        reference: Some(reference.to_owned()),
        detail: "Failed to check out change request.".to_owned(),
        reason: None,
        cause: Some((
            "BitbucketCheckoutError",
            "Bitbucket API failed in checkoutPullRequest: Failed to check out the Bitbucket pull \
             request."
                .to_owned(),
        )),
    }
}

/// The URLs a repository is cloned by (`normalizeRepositoryCloneUrls`).
fn clone_urls_of(raw: &Value) -> Option<CloneUrls> {
    let name = trimmed(&raw["full_name"])?;
    let cloned = |protocol: &str| {
        let links = raw["links"]["clone"].as_array()?;
        let link = links.iter().find(|link| {
            link["name"]
                .as_str()
                .is_some_and(|name| name.eq_ignore_ascii_case(protocol))
        })?;
        trimmed(&link["href"])
    };
    let page = trimmed(&raw["links"]["html"]["href"]);
    let https = cloned("https").or(page);
    Some(CloneUrls {
        https: https.unwrap_or(name).to_owned(),
        ssh: cloned("ssh").or(https).unwrap_or(name).to_owned(),
    })
}

/// `defaultChangeRequestTargetBranch`: the branching model's development
/// branch, or else the repository's main one. A model that cannot be read
/// counts for nothing.
fn target_branch(repository: &Value, model: Option<&Value>) -> Option<String> {
    let main = trimmed(&repository["mainbranch"]["name"]).map(str::to_owned);
    let Some(development) = model.and_then(development) else {
        return main;
    };
    if development["use_mainbranch"] == true || development["is_valid"] == false {
        return main;
    }
    let branch = trimmed(&development["branch"]["name"]);
    let named = trimmed(&development["name"]).filter(|name| *name != "null");
    branch.or(named).map(str::to_owned).or(main)
}

/// The `development` of a branching model that upstream's schema takes.
fn development(model: &Value) -> Option<&Value> {
    let development = model.get("development")?.as_object().is_some();
    let development = development.then(|| &model["development"])?;
    let flag = |key: &str| development.get(key).is_none_or(Value::is_boolean);
    let name = development.get("name");
    let name = name.is_none_or(|name| name.is_null() || name.is_string());
    let branch = match development.get("branch") {
        None | Some(Value::Null) => true,
        Some(Value::Object(branch)) => branch
            .get("name")
            .is_none_or(|name| trimmed(name).is_some()),
        Some(_) => false,
    };
    (flag("use_mainbranch") && flag("is_valid") && name && branch).then_some(development)
}

/// The workspace and branch of an `owner:branch` selector
/// (`parseSourceControlOwnerRef`).
fn owner_ref(selector: &str) -> Option<(&str, &str)> {
    let (owner, branch) = talia_prims::js::trim(selector).split_once(':')?;
    let owner_is_one =
        !owner.is_empty() && !owner.contains(|c: char| c == '/' || c.is_whitespace());
    let branch = talia_prims::js::trim(branch);
    (owner_is_one && !branch.is_empty()).then_some((owner, branch))
}

/// A failure of the lookup of the repository is said to be of that step.
fn step<'a>(call: &'a str, error: &BitbucketError) -> &'a str {
    match error {
        BitbucketError::NoRemote(_) | BitbucketError::Repository => "resolveRepository",
        _ => call,
    }
}

impl BranchLookup {
    /// The branch that a pull request of the checkout goes into unless another
    /// is named (`getDefaultBranch`).
    pub(super) async fn bitbucket_default_branch(
        &self,
        cwd: &str,
        repo: &Repo<'_>,
    ) -> Result<Option<String>, ForgeFailure> {
        const CALL: &str = "getRepository";
        let read = async {
            let (api, repository) = self.bitbucket_repository(cwd, repo, None).await?;
            let path = repository_path(&repository)?;
            let model = format!("{path}/branching-model");
            let (repository, model) =
                join(api.json(&path, CALL), api.json(&model, "getBranchingModel")).await;
            let repository = repository?;
            clone_urls_of(&repository).ok_or(BitbucketError::Invalid)?;
            Ok::<_, BitbucketError>(target_branch(&repository, model.ok().as_ref()))
        };
        read.await.map_err(|error| {
            let call = step(CALL, &error);
            refused(
                "getDefaultBranch",
                None,
                "Failed to get default branch.",
                call,
                &error,
            )
        })
    }

    /// Opens a pull request (`createPullRequest`), with one request that is
    /// not sent again. Bitbucket is asked for no draft: upstream does not.
    pub(super) async fn bitbucket_create(
        &self,
        cwd: &str,
        repo: &Repo<'_>,
        selector: &str,
        base: &str,
        title: &str,
        body: &str,
    ) -> Result<(), ForgeFailure> {
        const CALL: &str = "createPullRequest";
        let done = async {
            let (api, repository) = self.bitbucket_repository(cwd, repo, None).await?;
            let path = repository_path(&repository)?;
            let fork = owner_ref(selector);
            let branch = fork.map_or_else(|| talia_prims::js::trim(selector), |(_, branch)| branch);
            let mut source = json!({ "branch": { "name": branch } });
            if let Some((owner, _)) = fork {
                // The fork is named as this repository is: upstream says no other.
                let slug = repository.rsplit('/').next().unwrap_or_default();
                source["repository"] = json!({ "full_name": format!("{owner}/{slug}") });
            }
            let new = json!({
                "title": title,
                "description": body,
                "source": source,
                "destination": { "branch": { "name": base } },
            });
            let path = format!("{path}/pullrequests");
            let answer = api.send(Method::POST, &path, Some(&new)).await?;
            let made: Option<Value> = serde_json::from_slice(&answer.bytes).ok();
            made.as_ref()
                .and_then(pull)
                .ok_or(BitbucketError::Invalid)?;
            Ok::<_, BitbucketError>(())
        };
        done.await.map_err(|error| {
            let call = step(CALL, &error);
            refused(
                "createChangeRequest",
                Some(selector),
                "Failed to create change request.",
                call,
                &error,
            )
        })
    }

    /// `resolveRepository`: the `workspace/repository` asked about, of the
    /// address that names one, or of the checkout's remote.
    async fn bitbucket_repository(
        &self,
        cwd: &str,
        repo: &Repo<'_>,
        reference: Option<&str>,
    ) -> Result<(&Bitbucket, String), BitbucketError> {
        let nowhere = || BitbucketError::NoRemote(cwd.to_owned());
        let api = self.bitbucket.as_ref().ok_or_else(nowhere)?;
        let context = self.forge(cwd, repo, None).await;
        let context = context.filter(|forge| forge.kind == "bitbucket");
        // Another remote could be another repository.
        if context.as_ref().is_some_and(|forge| !served(api, forge)) {
            return Err(nowhere());
        }
        if let Some((_, repository)) = reference.and_then(linked) {
            return Ok((api, repository));
        }
        if let Some(found) = context.and_then(|forge| slug_of_remote(&forge.remote_url)) {
            return Ok((api, found));
        }
        let remotes = self.git.list_remotes(Path::new(cwd)).await;
        let found = remotes.ok().and_then(|remotes| {
            remotes.iter().find_map(|remote| {
                let forge = forge_of(&remote.url)?;
                served(api, &forge).then(|| slug_of_remote(&remote.url))?
            })
        });
        Ok((api, found.ok_or_else(nowhere)?))
    }

    /// The pull requests of one head branch, the last changed first.
    pub(super) async fn bitbucket_list(
        &self,
        repo: &Repo<'_>,
        selector: &str,
        wanted: Wanted,
        limit: u32,
    ) -> Result<Vec<HeadPullRequest>, BitbucketError> {
        let cwd = repo.folder().to_string_lossy();
        let (api, repository) = self.bitbucket_repository(&cwd, repo, None).await?;
        let selector = talia_prims::js::trim(selector);
        // `owner:branch` names the branch of a fork; the filter takes the name.
        let branch = selector
            .split_once(':')
            .filter(|(owner, _)| !owner.is_empty() && !owner.contains(['/', ' ']))
            .map(|(_, branch)| talia_prims::js::trim(branch))
            .filter(|branch| !branch.is_empty())
            .unwrap_or(selector);
        let states: &[&str] = match wanted {
            Wanted::Open => &["OPEN"],
            Wanted::All => &["OPEN", "MERGED", "DECLINED", "SUPERSEDED"],
        };
        let filter = states
            .iter()
            .map(|state| format!("state = \"{state}\""))
            .collect::<Vec<_>>();
        let filter = match filter.as_slice() {
            [one] => one.clone(),
            many => format!("({})", many.join(" OR ")),
        };
        let q = format!("source.branch.name = \"{}\" AND {filter}", literal(branch));
        let query = list_query(limit, &q, states);
        let path = repository_path(&repository)?;
        let path = format!("{path}/pullrequests?{query}");
        let (values, _) = api.page(&path, LIST).await?;
        values.iter().map(|raw| read(raw, LIST)).collect()
    }

    /// The pull request a number or an address names, and its repository.
    async fn bitbucket_named(
        &self,
        cwd: &str,
        repo: &Repo<'_>,
        reference: &str,
    ) -> Result<(String, Value), BitbucketError> {
        let found = self.bitbucket_repository(cwd, repo, Some(reference));
        let (api, repository) = found.await?;
        let path = repository_path(&repository)?;
        let id = encode_component(id_of(reference));
        let raw = api.json(&format!("{path}/pullrequests/{id}"), GET).await?;
        Ok((repository, raw))
    }

    /// Whether Bitbucket is asked about `reference` in the checkout at `cwd`:
    /// a pull request's address on bitbucket.org, or else what the checkout is
    /// on (`changeRequestProvider`).
    pub(super) async fn of_a_bitbucket(&self, cwd: &str, repo: &Repo<'_>, reference: &str) -> bool {
        if self.bitbucket.is_none() {
            return false;
        }
        if linked(reference).is_some_and(|(host, _)| host == "bitbucket.org") {
            return true;
        }
        let url = Url::parse(talia_prims::js::trim(reference)).ok();
        let host = url.as_ref().and_then(Url::host_str);
        if matches!(host, Some("github.com" | "gitlab.com" | "codeberg.org")) {
            return false;
        }
        let forge = self.forge(cwd, repo, None).await;
        forge.is_some_and(|forge| forge.kind == "bitbucket")
    }

    pub(super) async fn bitbucket_pull_request(
        &self,
        cwd: &str,
        repo: &Repo<'_>,
        reference: &str,
    ) -> Result<NamedPullRequest, ForgeFailure> {
        let found = self.bitbucket_named(cwd, repo, reference).await;
        let found = found.and_then(|(_, raw)| read(&raw, GET));
        let found = found.map_err(|error| {
            refused(
                "getChangeRequest",
                Some(reference),
                "Failed to get change request.",
                GET,
                &error,
            )
        })?;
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

    /// The remote of the repository the pull request comes from, added when
    /// there is none (`resolveCheckoutRemote`).
    async fn bitbucket_remote(
        &self,
        cwd: &str,
        repo: &Repo<'_>,
        source: &str,
        destination: &str,
        cross: bool,
        reference: &str,
    ) -> Result<String, ForgeFailure> {
        const OPERATION: &str = "checkoutChangeRequest";
        const DETAIL: &str = "Failed to check out change request.";
        let folder = Path::new(cwd);
        let failed_git = |error: talia_git::Error| not_checked_out(reference, &error);
        if !cross {
            let context = self.forge(cwd, repo, None).await;
            let context = context.filter(|forge| forge.kind == "bitbucket");
            let name = match &context {
                Some(context) => {
                    let remotes = self.git.list_remotes(folder).await.map_err(failed_git)?;
                    remotes
                        .into_iter()
                        .find(|remote| remote.url == context.remote_url)
                        .map(|remote| remote.name)
                }
                None => self.git.primary_remote_name(folder).await.ok(),
            };
            if let Some(name) = name {
                let url = match &context {
                    Some(context) => Some(context.remote_url.clone()),
                    None => repo.config(&format!("remote.{name}.url")).await,
                };
                let found = url
                    .filter(|url| forge_of(url).is_some_and(|forge| forge.kind == "bitbucket"))
                    .and_then(|url| slug_of_remote(&url));
                if found.is_some_and(|found| found.eq_ignore_ascii_case(source)) {
                    return Ok(name);
                }
            }
        }
        let urls = self.bitbucket_repository_urls(cwd, repo, source).await;
        let urls =
            urls.map_err(|error| refused(OPERATION, Some(reference), DETAIL, REPOSITORY, &error))?;
        // The first URL, before any `insteadOf`: the one git fetches from.
        let origin = self
            .checkout_git(
                cwd,
                "BitbucketApi.readOriginRemoteUrl",
                &["config", "--get-all", "remote.origin.url"],
            )
            .await
            .unwrap_or_default();
        let origin = talia_prims::js::trim(origin.split('\n').next().unwrap_or_default());
        let url = match remote::is_ssh(origin) {
            true => urls.ssh,
            false => urls.https,
        };
        let owner = match cross {
            true => source,
            false => destination,
        };
        let owner = owner.split('/').next().map(talia_prims::js::trim);
        let preferred = owner.filter(|owner| !owner.is_empty());
        let preferred = preferred.unwrap_or("bitbucket");
        self.git
            .ensure_remote(folder, preferred, &url, &remote::normalize_url)
            .await
            .map_err(failed_git)
    }

    async fn bitbucket_repository_urls(
        &self,
        cwd: &str,
        repo: &Repo<'_>,
        name: &str,
    ) -> Result<CloneUrls, BitbucketError> {
        // Only for the check that the checkout's Bitbucket is the API's.
        let (api, _) = self.bitbucket_repository(cwd, repo, None).await?;
        let name = slug(name).ok_or(BitbucketError::Repository)?;
        let raw = api.json(&repository_path(&name)?, REPOSITORY).await?;
        clone_urls_of(&raw).ok_or(BitbucketError::Unreadable(REPOSITORY))
    }

    /// `getRepositoryCloneUrls` of a repository named on a pull request's
    /// host.
    pub(super) async fn bitbucket_clone_urls(
        &self,
        cwd: &str,
        repo: &Repo<'_>,
        name: &str,
    ) -> Result<CloneUrls, ForgeFailure> {
        let urls = self.bitbucket_repository_urls(cwd, repo, name).await;
        urls.map_err(|error| {
            let detail = match &error {
                BitbucketError::Repository => {
                    "Bitbucket repositories must be specified as workspace/repository."
                }
                _ => "Failed to get repository clone URLs.",
            };
            refused("getRepositoryCloneUrls", None, detail, REPOSITORY, &error)
        })
    }

    /// Checks the pull request's branch out in the folder itself
    /// (`checkoutPullRequest`). A branch that is there is left where it is.
    pub(super) async fn bitbucket_check_out(
        &self,
        cwd: &str,
        repo: &Repo<'_>,
        reference: &str,
    ) -> Result<(), ForgeFailure> {
        let folder = Path::new(cwd);
        let failed_git = |error: talia_git::Error| not_checked_out(reference, &error);
        let failed = |error: BitbucketError| {
            let detail = "Failed to check out change request.";
            refused(
                "checkoutChangeRequest",
                Some(reference),
                detail,
                GET,
                &error,
            )
        };
        let found = self.bitbucket_named(cwd, repo, reference).await;
        let (repository, raw) = found.map_err(failed)?;
        let found = pull(&raw).ok_or_else(|| failed(BitbucketError::Unreadable(GET)))?;
        let destination = found.base_repository.unwrap_or(repository);
        let source = found.head_repository.unwrap_or_else(|| destination.clone());
        let cross = source != destination;
        let remote = self
            .bitbucket_remote(cwd, repo, &source, &destination, cross, reference)
            .await?;
        let head = &found.head_branch;
        let branch = match cross {
            // A fork's branch may be called like one of ours.
            true => format!(
                "t3code/pr-{}/{}",
                found.number,
                sanitize_branch_fragment(head)
            ),
            false => head.clone(),
        };
        let held = self.git.list_local_branch_names(folder).await;
        if held.map_err(failed_git)?.contains(&branch) {
            self.git
                .fetch_tracking_branch(folder, &remote, head)
                .await
                .map_err(failed_git)?;
        } else {
            self.git
                .fetch_into_local_branch(folder, &remote, head, &branch)
                .await
                .map_err(failed_git)?;
        }
        self.git
            .set_branch_upstream(folder, &branch, &remote, head)
            .await
            .map_err(failed_git)?;
        let (Ok(folder_name), Ok(ref_name)) = (NonBlankString::new(cwd), GitRefName::new(&*branch))
        else {
            return Err(failed(BitbucketError::Unreadable(GET)));
        };
        self.git
            .switch_ref(&VcsSwitchRefInput {
                cwd: folder_name,
                ref_name,
            })
            .await
            .map_err(failed_git)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{id_of, linked, slug_of_remote};

    #[test]
    fn what_names_a_pull_request() {
        assert_eq!(id_of(" #12 "), "12");
        assert_eq!(
            id_of("https://bitbucket.org/acme/web/pull-requests/5/overview"),
            "5"
        );
        assert_eq!(id_of("feature/4"), "feature/4");
        let (host, repository) =
            linked("https://Bitbucket.org/Acme/web/pull-requests/5/diff").unwrap();
        assert_eq!(
            (host.as_str(), repository.as_str()),
            ("bitbucket.org", "Acme/web")
        );
        assert_eq!(
            linked("https://example.test/acme/web/pull-requests/5"),
            None
        );
        assert_eq!(linked("https://bitbucket.org/acme/web/pull/5"), None);
    }

    #[test]
    fn the_repository_of_a_remote() {
        for url in [
            "git@bitbucket.org:acme/web.git",
            "ssh://git@bitbucket.org/acme/web.git",
            "https://octo@bitbucket.org/acme/web",
        ] {
            assert_eq!(slug_of_remote(url).as_deref(), Some("acme/web"), "{url}");
        }
        assert_eq!(slug_of_remote("https://bitbucket.org/acme"), None);
    }
}
