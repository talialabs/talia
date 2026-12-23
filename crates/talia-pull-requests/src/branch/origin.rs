//! Cursor Origin for the branch lookup, for a pull request somebody named and
//! for the git menu (`OriginSourceControlProvider`). The API answers, and the
//! program `origin` checks a pull request out.

use std::path::Path;
use std::sync::LazyLock;

use regex::Regex;
use serde_json::json;
use talia_kernel::{ForgeFailure, NamedPullRequest};
use talia_prims::DateTimeUtc;
use url::Url;

use super::azure::NewPull;
use super::head::Forge;
use super::repo::Repo;
use super::{BranchLookup, HeadPullRequest, Wanted};
use crate::github::{Method, State};
use crate::origin::{HOST, Kind, MISNAMED, Origin, OriginError, repository_path, segments};
use crate::origin_json::{Paged, Pull, Pulls, Repo as Repository};
use crate::remote;

/// Hosts whose own addresses name a pull request of theirs, wherever the
/// checkout is from.
const OTHERS: [&str; 7] = [
    "github.com",
    "gitlab.com",
    "codeberg.org",
    "bitbucket.org",
    "dev.azure.com",
    "git.cafe",
    "source.tanstack.com",
];

static PULL_PATH: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^/codebase/([^/]+/[^/]+)/pull/([0-9]+)(?:/|$)").ok());

/// A number that JavaScript counts exactly.
fn number_of(digits: &str) -> Option<u64> {
    let digits = Some(digits).filter(|it| it.bytes().all(|b| b.is_ascii_digit()));
    let number = digits?.parse().ok()?;
    (1..=9_007_199_254_740_991)
        .contains(&number)
        .then_some(number)
}

/// The repository and number in a pull request's address on cursor.com
/// (`parseChangeRequestUrl`).
fn linked(reference: &str) -> Option<(String, u64)> {
    let url = Url::parse(talia_prims::js::trim(reference)).ok()?;
    let host = url.host_str()?;
    if !matches!(url.scheme(), "http" | "https") || !matches!(host, "cursor.com" | "www.cursor.com")
    {
        return None;
    }
    let found = PULL_PATH.as_ref()?.captures(url.path())?;
    let number = number_of(found.get(2)?.as_str())?;
    Some((found.get(1)?.as_str().to_lowercase(), number))
}

/// `pullReference`: an address names its own repository, which need not be the
/// checkout's. One of another host names nothing here.
fn named(reference: &str) -> (Option<String>, Option<u64>) {
    let reference = talia_prims::js::trim(reference);
    if Url::parse(reference).is_ok() {
        return match linked(reference) {
            Some((repository, number)) => (Some(repository), Some(number)),
            None => (None, None),
        };
    }
    let digits = reference.strip_prefix('#').unwrap_or(reference);
    (None, number_of(digits))
}

fn millis(time: Option<&str>) -> Option<i64> {
    DateTimeUtc::parse(time?).map(DateTimeUtc::millis)
}

/// `toOriginChangeRequest`
fn head_pull_request(pull: &Pull) -> Option<HeadPullRequest> {
    Some(HeadPullRequest {
        number: i64::try_from(pull.number()).ok()?,
        title: pull.title.clone(),
        url: pull.web_url.clone(),
        base_ref: pull.base.name.clone(),
        head_ref: pull.head.name.clone(),
        head_sha: pull.head_sha().map(str::to_owned),
        state: match pull.state() {
            "merged" => State::Merged,
            "closed" => State::Closed,
            _ => State::Open,
        },
        is_draft: pull.is_draft(),
        updated_at: millis(pull.said_updated_at()),
        closed_at: pull.closed_at().map(str::to_owned),
        merged_at: pull.merged_at().map(str::to_owned),
        is_cross_repository: None,
        head_repository: None,
        head_owner: None,
    })
}

/// The failure as the provider reports it.
pub(super) fn refused(
    operation: &'static str,
    reference: Option<&str>,
    error: &OriginError,
) -> ForgeFailure {
    let detail = error.to_string();
    ForgeFailure {
        operation,
        reference: reference.map(str::to_owned),
        detail: detail.clone(),
        reason: None,
        cause: Some((
            "OriginCliError",
            format!("Cursor Origin failed in {operation}: {detail}"),
        )),
    }
}

fn not_found(detail: impl Into<String>) -> OriginError {
    OriginError::new(Kind::NotFound, detail)
}

fn unbuilt() -> OriginError {
    OriginError::new(Kind::Failed, "Cursor Origin is not read by this server.")
}

/// Where requests about a checkout go.
struct Place {
    repository: String,
    /// The remote it was read from, where the checkout has one that is known.
    remote: Option<String>,
}

impl BranchLookup {
    fn origin_api(&self) -> Result<&Origin, OriginError> {
        let host = self.origin.as_ref().ok_or_else(unbuilt)?;
        Ok(host.0.as_ref())
    }

    /// The forge of the folder's remote, if that is Cursor Origin.
    pub(super) async fn origin_forge(
        &self,
        cwd: &str,
        repo: &Repo<'_>,
        remote: Option<&str>,
    ) -> Option<Forge> {
        self.origin.as_ref()?;
        let forge = self.forge(cwd, repo, remote).await?;
        (forge.kind == "cursor-origin").then_some(forge)
    }

    /// Whether Cursor Origin is asked about `reference` in the checkout at
    /// `cwd`: a pull request's address on cursor.com, or else what the checkout
    /// is on.
    pub(super) async fn of_an_origin(&self, cwd: &str, repo: &Repo<'_>, reference: &str) -> bool {
        if self.origin.is_none() {
            return false;
        }
        if linked(reference).is_some() {
            return true;
        }
        let url = Url::parse(talia_prims::js::trim(reference)).ok();
        let host = url.as_ref().and_then(Url::host_str);
        if host.is_some_and(|it| OTHERS.contains(&it) || it.ends_with(".visualstudio.com")) {
            return false;
        }
        self.origin_forge(cwd, repo, None).await.is_some()
    }

    /// `resolveRepository`: the repository of the remote that `forge` was read
    /// off, or else of the folder's first remote.
    async fn origin_place(
        &self,
        cwd: &str,
        repo: &Repo<'_>,
        forge: Option<Forge>,
    ) -> Result<Place, OriginError> {
        let folder = Path::new(cwd);
        let (url, remote) = match forge {
            Some(forge) => {
                let remotes = self.git.list_remotes(folder).await.unwrap_or_default();
                let found = remotes.into_iter().find(|it| it.url == forge.remote_url);
                (Some(forge.remote_url), found.map(|it| it.name))
            }
            None => match self.git.primary_remote_name(folder).await {
                Ok(name) => (repo.remote_url(&name).await, Some(name)),
                Err(_) => (None, None),
            },
        };
        let url = url.filter(|url| remote::remote_host(url).as_deref() == Some(HOST));
        let repository = url.as_deref().and_then(remote::path_from_url);
        let repository =
            repository.ok_or_else(|| not_found("This checkout has no Cursor Origin remote."))?;
        let refused = || OriginError::new(Kind::Failed, MISNAMED);
        Ok(Place {
            repository: segments(&repository).ok_or_else(refused)?,
            remote,
        })
    }

    /// The pull requests of one head branch, the last changed first.
    pub(super) async fn origin_list(
        &self,
        repo: &Repo<'_>,
        forge: &Forge,
        selector: &str,
        wanted: Wanted,
        limit: u32,
    ) -> Result<Vec<HeadPullRequest>, OriginError> {
        let origin = self.origin_api()?;
        let cwd = repo.folder().to_string_lossy();
        let place = self.origin_place(&cwd, repo, Some(forge.clone())).await?;
        let state = match wanted {
            Wanted::Open => "open",
            Wanted::All => "all",
        };
        let query = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("head", source_branch(selector))
            .append_pair("state", state)
            .append_pair("pageSize", &limit.clamp(1, 100).to_string())
            .append_pair("sortBy", "updated")
            .finish();
        let path = format!("{}/pulls?{query}", repository_path(&place.repository)?);
        let (pulls, _) = origin.get::<Pulls>(&cwd, &path).await?.taken();
        Ok(pulls.iter().filter_map(head_pull_request).collect())
    }

    pub(super) async fn origin_pull_request(
        &self,
        cwd: &str,
        repo: &Repo<'_>,
        reference: &str,
    ) -> Result<NamedPullRequest, ForgeFailure> {
        let read = async {
            let (repository, number) = named(reference);
            let repository = match repository {
                Some(repository) => repository,
                None => {
                    let forge = self.origin_forge(cwd, repo, None).await;
                    self.origin_place(cwd, repo, forge).await?.repository
                }
            };
            let number = number.ok_or_else(|| {
                not_found("Specify a pull request number or Cursor Origin pull request URL.")
            })?;
            let path = format!("{}/pulls/{number}", repository_path(&repository)?);
            let pull = self.origin_api()?.get::<Pull>(cwd, &path).await?;
            head_pull_request(&pull).ok_or_else(OriginError::unreadable)
        };
        let found = read.await;
        let found = found.map_err(|error| refused("getChangeRequest", Some(reference), &error))?;
        Ok(NamedPullRequest {
            number: found.number,
            title: found.title,
            url: found.url,
            base: found.base_ref,
            head: found.head_ref,
            state: found.state.text(),
            head_sha: found.head_sha,
            cross_repository: false,
            head_repository: None,
            head_owner: None,
        })
    }

    /// Has `origin` check the pull request out in the folder itself.
    pub(super) async fn origin_check_out(
        &self,
        cwd: &str,
        repo: &Repo<'_>,
        reference: &str,
    ) -> Result<(), ForgeFailure> {
        let done = async {
            let forge = self.origin_forge(cwd, repo, None).await;
            let Place { repository, remote } = self.origin_place(cwd, repo, forge).await?;
            let (linked, number) = named(reference);
            let trimmed = talia_prims::js::trim(reference);
            // The program would read a leading dash as an option.
            if number.is_none() && (trimmed.is_empty() || trimmed.starts_with('-')) {
                return Err(not_found(
                    "Specify a pull request number, branch, or Cursor Origin pull request URL.",
                ));
            }
            if let Some(linked) = linked
                && linked != repository.to_lowercase()
            {
                return Err(not_found(format!(
                    "That pull request is in {linked}, not this checkout's {repository}."
                )));
            }
            let remote = remote.unwrap_or_else(|| "origin".to_owned());
            let number = number.map(|number| number.to_string());
            let target = number.as_deref().unwrap_or(trimmed);
            let args = [
                "pr",
                "checkout",
                "-R",
                &repository,
                "--remote",
                &remote,
                target,
            ];
            self.origin_api()?.execute(cwd, &args).await.map(drop)
        };
        done.await
            .map_err(|error| refused("checkoutChangeRequest", Some(reference), &error))
    }

    /// Opens a pull request with one request, which is not sent again.
    pub(super) async fn origin_create(
        &self,
        cwd: &str,
        repo: &Repo<'_>,
        new: NewPull<'_>,
    ) -> Result<(), ForgeFailure> {
        let done = async {
            let forge = self.origin_forge(cwd, repo, None).await;
            let place = self.origin_place(cwd, repo, forge).await?;
            let path = format!("{}/pulls", repository_path(&place.repository)?);
            // Origin makes a draft unless it is told otherwise.
            let body = json!({
                "title": new.title,
                "body": new.body,
                "head": source_branch(new.head),
                "base": new.base,
                "draft": new.draft,
            });
            let origin = self.origin_api()?;
            origin.write(cwd, Method::POST, &path, &body).await
        };
        done.await
            .map_err(|error| refused("createChangeRequest", Some(new.head), &error))
    }

    pub(super) async fn origin_default_branch(
        &self,
        cwd: &str,
        repo: &Repo<'_>,
    ) -> Result<Option<String>, ForgeFailure> {
        let read = async {
            let forge = self.origin_forge(cwd, repo, None).await;
            let place = self.origin_place(cwd, repo, forge).await?;
            let path = repository_path(&place.repository)?;
            let found = self.origin_api()?.get::<Repository>(cwd, &path).await?;
            Ok::<_, OriginError>(found.default_branch)
        };
        read.await
            .map_err(|error| refused("getDefaultBranch", None, &error))
    }
}

/// `normalizeSourceBranch`: the branch of an `owner:branch` selector.
fn source_branch(selector: &str) -> &str {
    let selector = talia_prims::js::trim(selector);
    selector
        .split_once(':')
        .filter(|(owner, _)| {
            !owner.is_empty() && !owner.contains(|c: char| c == '/' || c.is_whitespace())
        })
        .map(|(_, branch)| talia_prims::js::trim(branch))
        .filter(|branch| !branch.is_empty())
        .unwrap_or(selector)
}

#[cfg(test)]
mod tests {
    use super::{named, source_branch};

    #[test]
    fn what_names_a_pull_request() {
        assert_eq!(named(" #12 "), (None, Some(12)));
        assert_eq!(named("0"), (None, None));
        assert_eq!(named("feature/4"), (None, None));
        let address = "https://www.cursor.com/codebase/Acme/web/pull/5/files?x=1";
        assert_eq!(named(address), (Some("acme/web".into()), Some(5)));
        assert_eq!(named("https://github.com/acme/web/pull/5"), (None, None));
        assert_eq!(
            named("https://cursor.com/codebase/acme/pull/5"),
            (None, None)
        );
    }

    #[test]
    fn a_branch_is_named_without_its_owner() {
        assert_eq!(source_branch("octo:feature/x"), "feature/x");
        assert_eq!(source_branch("feature/x"), "feature/x");
    }
}
