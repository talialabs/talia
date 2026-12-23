//! What is asked of TanStack Source's API
//! (`TanStackSourcePullRequestProvider.ts`). The token goes with every
//! request and to `source.tanstack.com` alone, which [`Api`] holds.

use std::collections::{HashMap, HashSet};

use futures_util::future::try_join3;
use futures_util::stream::{self, StreamExt};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use crate::hosted::{Api, ApiError, Forge, HostReason};
use crate::remote::encode_component;
use crate::summary::{ReadFailure, Reason};
use crate::tanstack_json::{self as wire, CiJob, CiRun, Files, MergeChecks, Pull, Stack};

pub(crate) const KIND: &str = "tanstack-source";
pub(crate) const HOST: &str = "source.tanstack.com";

const MISSING: &str = "Install the src CLI and run `src auth login --web`, save a TanStack Source token in Settings, or set SRC_TOKEN on the server.";
const UNAUTHENTICATED: &str = "TanStack Source refused the server's credential. Run `src auth login --web` again, or replace the token saved in Settings.";

const CI_RUNS_LIMIT: u32 = 30;
const CI_RUN_PAGES: usize = 3;
/// Runs at one head whose jobs are read, re-runs included.
const MAX_CI_RUNS: usize = 12;

pub(crate) fn failed(detail: impl Into<String>) -> ApiError {
    ApiError {
        reason: HostReason::Failed,
        detail: detail.into(),
        retry_at: None,
        unclear: false,
        status: None,
    }
}

/// A success that says nothing talia can read.
pub(crate) fn unreadable() -> ApiError {
    ApiError {
        unclear: true,
        status: None,
        ..failed("TanStack Source returned an unreadable response.")
    }
}

/// `owner/name` from the API spelling or either web spelling of the owner,
/// `.git` dropped (`tanStackSourceRepositoryPath`).
fn served(path: &str) -> Option<String> {
    let path = talia_prims::js::trim(path).trim_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    let path = wire::without_owner_mark(path);
    let (owner, name) = path.split_once('/')?;
    let segment = |text: &str| {
        !matches!(text, "" | "." | "..")
            && text
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
    };
    (segment(owner) && segment(name)).then(|| path.clone())
}

/// A private pull request is one of the public repository's.
pub(crate) fn public_repository(repository: &str) -> &str {
    let cut = repository.len().checked_sub(".private".len());
    let parts = cut.and_then(|cut| repository.split_at_checked(cut));
    match parts {
        Some((public, mark)) if mark.eq_ignore_ascii_case(".private") => public,
        _ => repository,
    }
}

/// The repository an http or https address on TanStack Source names, a
/// private companion as it is named (`parseTanStackSourceRemote`).
pub(crate) fn of_remote(remote: &str) -> Option<String> {
    let url = url::Url::parse(talia_prims::js::trim(remote)).ok()?;
    let web = matches!(url.scheme(), "http" | "https");
    let host = url.host_str()?.eq_ignore_ascii_case(HOST);
    (web && host).then(|| served(url.path()))?
}

/// `owner/name` of a repository given by name or by address.
pub(crate) fn named(repository: &str) -> Option<String> {
    of_remote(repository).or_else(|| served(repository))
}

/// The repository and number of a pull request's page
/// (`parsePullRequestUrl`).
pub(crate) fn of_pull_url(reference: &str) -> Option<(String, u64)> {
    let url = url::Url::parse(talia_prims::js::trim(reference)).ok()?;
    let web = matches!(url.scheme(), "http" | "https");
    if !web || !url.host_str()?.eq_ignore_ascii_case(HOST) {
        return None;
    }
    let mut parts = url.path().strip_prefix('/')?.split('/');
    let (owner, name) = (parts.next()?, parts.next()?);
    let (kind, number) = (parts.next()?, parts.next()?);
    let number = pull_number(number).filter(|_| kind == "pull")?;
    let repository = served(&format!("{owner}/{name}"))?;
    Some((public_repository(&repository).to_owned(), number))
}

/// A pull request's number as text: no sign, no leading nought.
pub(crate) fn pull_number(digits: &str) -> Option<u64> {
    let plain = !digits.starts_with('0') && digits.bytes().all(|b| b.is_ascii_digit());
    let number: u64 = plain.then(|| digits.parse().ok())??;
    // Beyond this upstream's numbers are not whole.
    (number < (1 << 53)).then_some(number)
}

/// What is said of a write that got no answer to go by: the request may have
/// arrived and been done. `None` when TanStack Source did answer.
pub(crate) fn unclear(error: &ApiError) -> Option<&'static str> {
    error.unclear.then_some(
        "TanStack Source gave no clear answer. It may have been done; look there before trying \
         again.",
    )
}

/// The API's path of `repository` as it is named, a private companion
/// included.
pub(crate) fn contents_path(host: &str, repository: &str) -> Result<String, ApiError> {
    let served = served(repository).filter(|_| Forge::TanStackSource.host(host).is_some());
    let served = served.ok_or_else(|| {
        failed(format!(
            "TanStack Source serves owner/name repositories on {HOST}."
        ))
    })?;
    Ok(format!("/repos/{served}"))
}

/// Upstream's `PullRequestError` for a failed `operation`.
pub(crate) fn unavailable(error: &ApiError, operation: &str) -> Value {
    let (reason, requirement) = match error.reason {
        HostReason::MissingTool => ("cli-missing", MISSING),
        HostReason::Unauthenticated => ("cli-unauthenticated", UNAUTHENTICATED),
        _ => {
            let mut wire = json!({
                "_tag": "PullRequestOperationError",
                "operation": operation,
                "detail": error.detail,
            });
            if error.reason == HostReason::NotFound {
                wire["reason"] = json!("not-found");
            }
            return wire;
        }
    };
    json!({
        "_tag": "PullRequestUnavailableError",
        "reason": reason,
        "provider": KIND,
        "requirement": requirement,
    })
}

/// What a list says of a host whose account could not be read.
pub(crate) fn requirement(error: &ApiError) -> &str {
    match error.reason {
        HostReason::MissingTool => MISSING,
        HostReason::Unauthenticated => UNAUTHENTICATED,
        _ => &error.detail,
    }
}

/// The failure of a read nobody waits for.
pub(crate) fn read_failure(error: &ApiError, operation: &'static str) -> ReadFailure {
    ReadFailure {
        reason: match error.reason {
            HostReason::MissingTool => Reason::MissingTool,
            HostReason::Unauthenticated => Reason::Unauthenticated,
            HostReason::NotFound => Reason::NotFound,
            HostReason::RateLimited => Reason::RateLimited(error.retry_at),
            HostReason::Failed => Reason::Failed,
        },
        detail: error.detail.clone(),
        operation,
    }
}

/// An answer as `T`.
pub(crate) fn decoded<T: DeserializeOwned>(body: &str) -> Result<T, ApiError> {
    wire::read(body).ok_or_else(unreadable)
}

/// The query of a page of a pull request's CI runs. Its writer is not `Send`,
/// so it is done with before the page is asked for.
fn runs_query(number: u64, cursor: Option<&str>) -> String {
    let mut query = url::form_urlencoded::Serializer::new(String::new());
    query.append_pair("pull", &number.to_string());
    query.append_pair("limit", &CI_RUNS_LIMIT.to_string());
    if let Some(cursor) = cursor {
        query.append_pair("cursor", cursor);
    }
    query.finish()
}

/// One repository on TanStack Source.
#[derive(Clone, Copy)]
pub(crate) struct Client<'a> {
    pub api: &'a Api,
    pub host: &'a str,
    pub repository: &'a str,
}

impl Client<'_> {
    pub(crate) async fn get(&self, path: &str) -> Result<String, ApiError> {
        let forge = Forge::TanStackSource;
        self.api.request(forge, self.host, "GET", path, None).await
    }

    pub(crate) async fn read<T: DeserializeOwned>(&self, path: &str) -> Result<T, ApiError> {
        decoded(&self.get(path).await?)
    }

    /// A write, sent once whatever comes of it.
    pub(crate) async fn send(
        &self,
        method: &'static str,
        path: &str,
        body: Option<&Value>,
    ) -> Result<(), ApiError> {
        let forge = Forge::TanStackSource;
        let sent = self.api.request(forge, self.host, method, path, body);
        sent.await.map(drop)
    }

    /// Where pull requests, checks and labels live: the public repository.
    pub(crate) fn base(&self) -> Result<String, ApiError> {
        contents_path(self.host, public_repository(self.repository))
    }

    pub(crate) fn pull_path(&self, number: u64) -> Result<String, ApiError> {
        Ok(format!("{}/pulls/{number}", self.base()?))
    }

    pub(crate) async fn pull(&self, number: u64) -> Result<Pull, ApiError> {
        self.read(&self.pull_path(number)?).await
    }

    pub(crate) async fn files(&self, number: u64) -> Result<Files, ApiError> {
        let path = format!("{}/files", self.pull_path(number)?);
        self.read(&path).await
    }

    pub(crate) async fn stack(&self, number: u64) -> Result<Stack, ApiError> {
        let path = format!("{}/stack", self.pull_path(number)?);
        self.read(&path).await
    }

    /// The checks of `head` and the merge rules of the base branch.
    pub(crate) async fn checks(
        &self,
        number: u64,
        head: Option<&str>,
    ) -> Result<(Vec<Value>, Option<MergeChecks>), ApiError> {
        let Some(head) = head else {
            return Ok((Vec::new(), None));
        };
        let query = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("sha", head)
            .finish();
        let runs = format!("{}/check-runs?{query}", self.base()?);
        let rules = format!("{}/checks", self.pull_path(number)?);
        // Without its run a job still shows; it just links to no log.
        let jobs =
            async { Ok::<_, ApiError>(self.ci_jobs(number, head).await.unwrap_or_default()) };
        // A refused read ends the others (`Effect.all`).
        let (runs, jobs, rules) = try_join3(
            self.read::<Vec<wire::CheckRun>>(&runs),
            jobs,
            self.read::<MergeChecks>(&rules),
        )
        .await?;
        let required: HashSet<String> = rules.checks.iter().map(|one| one.name.clone()).collect();
        Ok((wire::checks(&runs, &jobs, &required), Some(rules)))
    }

    /// The CI jobs of every run at `head`, by job id. Runs come newest first.
    async fn ci_jobs(&self, number: u64, head: &str) -> Result<HashMap<String, CiJob>, ApiError> {
        let base = self.base()?;
        let mut runs: Vec<CiRun> = Vec::new();
        let mut cursor: Option<String> = None;
        for _ in 0..CI_RUN_PAGES {
            let path = format!("{base}/ci/runs?{}", runs_query(number, cursor.as_deref()));
            let listed: wire::CiRuns = self.read(&path).await?;
            let before = runs.len();
            runs.extend(listed.items.into_iter().filter(|run| run.head_sha == head));
            // Runs of older heads follow the head's own, so a page past them
            // ends the search.
            let past = runs.len() == before && !runs.is_empty();
            match listed.next {
                Some(next) if !past => cursor = Some(next),
                _ => break,
            }
        }
        runs.truncate(MAX_CI_RUNS);
        let paths: Vec<String> = runs
            .iter()
            .map(|run| format!("{base}/ci/runs/{}", encode_component(&run.id)))
            .collect();
        let client = *self;
        let details = stream::iter(paths)
            .map(|path| async move { client.read::<wire::CiRunDetail>(&path).await })
            .buffered(4)
            .collect::<Vec<_>>()
            .await;
        let mut jobs = HashMap::new();
        for (run, detail) in runs.iter().zip(details) {
            for job in detail?.jobs {
                if let Some(id) = job.job_id {
                    let job = CiJob {
                        workflow: run.workflow.clone(),
                        key: job.key,
                        run_url: run.html_url.clone(),
                    };
                    jobs.insert(id, job);
                }
            }
        }
        Ok(jobs)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_owner_and_a_name_are_served() {
        for (given, path) in [
            ("acme/app", Some("acme/app")),
            ("/@acme/app.git/", Some("acme/app")),
            ("%40acme/app.private", Some("acme/app.private")),
            ("acme", None),
            ("acme/app/extra", None),
            ("acme/..", None),
            ("./app", None),
            ("acme/a%2Fb", None),
            ("acme/a b", None),
            ("acme/a?b", None),
        ] {
            assert_eq!(served(given).as_deref(), path, "{given}");
        }
        for (given, of) in [
            (
                "https://source.tanstack.com/@acme/app/pull/5/files",
                Some(5),
            ),
            (
                "https://Source.TanStack.com/acme/app.private/pull/5",
                Some(5),
            ),
            ("https://source.tanstack.com/%40acme/app/pull/5", Some(5)),
            ("https://source.tanstack.com/@acme/app/pull/05", None),
            ("https://source.tanstack.com/@acme/app/issues/5", None),
            ("https://source.tanstack.com/@acme/pull/5", None),
            ("https://source.tanstack.com.example.com/a/b/pull/5", None),
            ("git@source.tanstack.com:acme/app/pull/5", None),
        ] {
            let found = of_pull_url(given);
            assert_eq!(found, of.map(|n| ("acme/app".to_owned(), n)), "{given}");
        }
        assert_eq!(public_repository("acme/app.Private"), "acme/app");
        assert_eq!(public_repository("acme/app"), "acme/app");
        assert!(contents_path("example.com", "acme/app").is_err());
    }
}
