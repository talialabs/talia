//! The logs of a `GitCafe` pull request's checks, and running failed checks
//! again (`getCheckLogs` and `rerunChecks` of `GitCafePullRequestProvider.ts`).
//! A log is one `GitCafe`'s GitHub mirror ran; only a run of `GitCafe` Actions
//! can run again. Both ids are read from the check's address, and the request
//! is made below the pull request's own repository.

use std::collections::HashMap;
use std::sync::LazyLock;

use futures_util::stream::{self, StreamExt};
use indexmap::IndexSet;
use regex::Regex;
use serde_json::{Value, json};

use crate::check_logs::{DEFAULT_CHECK_LOGS, DEFAULT_TAIL_LINES, job_id, selected, tail};
use crate::gitcafe::{GitCafe, pull_path, repository_path, segment, unreadable};
use crate::gitcafe_json as said;
use crate::gitcafe_page::unavailable;
use crate::hosted::{ApiError, Forge, HostReason};
use crate::list::{Listing, Repository};
use crate::origin::UNCLEAR;

/// The end of a log that is asked for, in bytes.
const LOG_BYTES: usize = 256 * 1024;
const NO_LOG: &str = "GitCafe holds no log for this check. Open its url.";
const NO_RERUN: &str = "GitCafe cannot re-run this check.";
const ON_MIRROR: &str = "This check ran on the GitHub mirror, so GitCafe cannot re-run it. \
                         Re-run it on GitHub.";

static RUN_URL: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"/actions/runs/(actwfrun_[A-Za-z0-9]+)").ok());

/// The `GitCafe` Actions run a check's address names.
fn run_id(url: Option<&str>) -> Option<&str> {
    let found = RUN_URL.as_ref()?.captures(url?)?.get(1)?;
    Some(found.as_str())
}

/// Sign-in, rate-limit and missing-tool failures are the call's; the rest are
/// one check's.
fn of_the_call(error: &ApiError) -> bool {
    !matches!(error.reason, HostReason::NotFound | HostReason::Failed)
}

/// The last `lines` lines of one check's log, and whether there were more.
async fn check_log(
    api: &GitCafe,
    host: &str,
    path: &str,
    lines: usize,
) -> Result<(String, bool), ApiError> {
    let log = api.get(host, path).await?;
    let content = log["content"].as_str();
    let cut = log["truncated"].as_bool();
    let (content, cut) = content.zip(cut).ok_or_else(unreadable)?;
    let (log, shortened) = tail(content, lines);
    Ok((log.to_owned(), shortened || cut))
}

/// The checks of a pull request as they are now.
async fn fresh_checks(
    api: &GitCafe,
    repository: &Repository,
    number: u64,
) -> Result<Vec<Value>, ApiError> {
    let (host, name) = (repository.host.as_str(), repository.name.as_str());
    let pull = api.pull(host, name, number).await?;
    let Some(head) = pull["headOid"].as_str() else {
        return Ok(Vec::new());
    };
    let path = format!(
        "{}/commits/{}/checks",
        repository_path(name)?,
        segment(head)?
    );
    let (runs, _) = api.pages(host, &path).await?;
    Ok(said::checks(&runs))
}

impl Listing {
    /// `pullRequests.checkLogs` of a `GitCafe` pull request; `None` for one on
    /// another forge.
    pub async fn gitcafe_check_logs(&self, input: &Value) -> Option<Result<Value, Value>> {
        let (api, repository) = self.on_gitcafe(input).await?;
        Some(gitcafe_logs(api, &repository, input).await)
    }

    /// `pullRequests.rerunChecks` of a `GitCafe` pull request; `None` for one
    /// on another forge.
    pub async fn gitcafe_rerun_checks(&self, input: &Value) -> Option<Result<Value, Value>> {
        let (api, repository) = self.on_gitcafe(input).await?;
        Some(gitcafe_rerun(api, &repository, input).await)
    }
}

async fn gitcafe_logs(
    api: &GitCafe,
    repository: &Repository,
    input: &Value,
) -> Result<Value, Value> {
    const OPERATION: &str = "checkLogs";
    let failed = |error: ApiError| unavailable(&error, OPERATION);
    let number = input["number"].as_u64().unwrap_or_default();
    pull_path(&repository.name, number).map_err(failed)?;
    let checks = fresh_checks(api, repository, number)
        .await
        .map_err(failed)?;
    let named = input["check"].as_str();
    let chosen = selected(&checks, named, OPERATION).map_err(|no| no.0)?;
    let shown = if named.is_some() {
        chosen.len()
    } else {
        chosen.len().min(DEFAULT_CHECK_LOGS)
    };
    let lines = input["tailLines"].as_u64().unwrap_or(DEFAULT_TAIL_LINES);
    let lines = usize::try_from(lines).unwrap_or(usize::MAX);
    let base = repository_path(&repository.name).map_err(failed)?;
    let host = repository.host.as_str();
    // Made before the stream, so that the callers' futures stay `Send`.
    let reads: Vec<_> = chosen[..shown]
        .iter()
        .map(|check| {
            let path = job_id(check["url"].as_str())
                .map(|id| format!("{base}/ci/github/checks/{id}/log?tailBytes={LOG_BYTES}"));
            async move {
                match path {
                    Some(path) => check_log(api, host, &path, lines).await.map(Some),
                    None => Ok(None),
                }
            }
        })
        .collect();
    let read: Vec<_> = stream::iter(reads).buffered(4).collect().await;
    let mut logs = Vec::new();
    for (check, read) in chosen.iter().zip(read) {
        let (log, truncated, detail) = match read {
            Ok(Some((log, truncated))) => (Some(log), truncated, None),
            Ok(None) => (None, false, Some(NO_LOG.to_owned())),
            Err(error) if of_the_call(&error) => return Err(failed(error)),
            Err(error) => (None, false, Some(error.detail)),
        };
        logs.push(json!({
            "name": check["name"],
            "url": check["url"],
            "log": log,
            "truncated": truncated,
            "detail": detail,
        }));
    }
    logs.extend(chosen[shown..].iter().map(|check| {
        json!({
            "name": check["name"],
            "url": check["url"],
            "log": null,
            "truncated": false,
            "detail": "Not read, to keep the reply short. Ask for this check by name.",
        })
    }));
    Ok(logs.into())
}

async fn gitcafe_rerun(
    api: &GitCafe,
    repository: &Repository,
    input: &Value,
) -> Result<Value, Value> {
    const OPERATION: &str = "rerunChecks";
    let failed = |error: ApiError| unavailable(&error, OPERATION);
    let number = input["number"].as_u64().unwrap_or_default();
    pull_path(&repository.name, number).map_err(failed)?;
    let checks = fresh_checks(api, repository, number)
        .await
        .map_err(failed)?;
    let chosen = selected(&checks, input["check"].as_str(), OPERATION).map_err(|no| no.0)?;
    let base = repository_path(&repository.name).map_err(failed)?;
    let host = repository.host.as_str();
    // Checks of one run start it again once.
    let runs: IndexSet<&str> = chosen
        .iter()
        .filter_map(|check| run_id(check["url"].as_str()))
        .collect();
    let asked: Vec<_> = runs
        .into_iter()
        .map(|run| {
            let path = format!("{base}/actions/runs/{run}/rerun");
            async move {
                // Any success is a yes: what it says is not read.
                let sent = api.api.request(Forge::GitCafe, host, "POST", &path, None);
                (run, sent.await.map(drop))
            }
        })
        .collect();
    let asked: Vec<_> = stream::iter(asked).buffered(2).collect().await;
    // Once a run has started, or may have, the answer says which: a failure of
    // the whole call would not.
    let started = asked.iter().any(|(_, sent)| match sent {
        Ok(()) => true,
        Err(error) => error.unclear,
    });
    let mut outcomes = HashMap::new();
    for (run, sent) in asked {
        let why = match sent {
            Ok(()) => None,
            Err(error) if !started && of_the_call(&error) => return Err(failed(error)),
            Err(error) if error.unclear => Some(format!("{} {UNCLEAR}", error.detail)),
            Err(error) => Some(error.detail),
        };
        outcomes.insert(run, why);
    }
    let results = chosen.iter().map(|check| {
        let url = check["url"].as_str();
        let detail = match run_id(url) {
            Some(run) => outcomes.get(run).cloned().flatten(),
            None if job_id(url).is_none() => Some(NO_RERUN.to_owned()),
            None => Some(ON_MIRROR.to_owned()),
        };
        json!({
            "name": check["name"],
            "rerun": detail.is_none(),
            "detail": detail,
        })
    });
    Ok(results.collect::<Vec<_>>().into())
}

#[cfg(test)]
mod tests {
    use super::run_id;

    #[test]
    fn a_run_is_named_only_by_a_plain_id() {
        let base = "https://git.cafe/a/b/actions/runs";
        assert_eq!(
            run_id(Some(&format!("{base}/actwfrun_Ab1"))),
            Some("actwfrun_Ab1")
        );
        assert_eq!(
            run_id(Some(&format!("{base}/actwfrun_Ab1/../../x"))),
            Some("actwfrun_Ab1")
        );
        assert_eq!(run_id(Some(&format!("{base}/12"))), None);
        assert_eq!(run_id(Some(&format!("{base}/actwfrun_"))), None);
        assert_eq!(run_id(None), None);
    }
}
