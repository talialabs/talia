//! The logs of a TanStack Source pull request's checks, and running one again.
//! The run and job of a check are read from its address, and only there: the
//! requests are made below the pull request's own repository.

use std::collections::HashMap;
use std::sync::LazyLock;

use futures_util::stream::{self, StreamExt};
use indexmap::IndexSet;
use regex::Regex;
use serde::Deserialize;
use serde_json::{Value, json};
use url::Url;

use crate::check_logs::{DEFAULT_CHECK_LOGS, DEFAULT_TAIL_LINES, selected, tail};
use crate::hosted::{Api, ApiError, Forge, HostReason};
use crate::list::{Listing, Repository};
use crate::remote::encode_component;
use crate::tanstack::{Client, unavailable, unclear};

const NO_LOG: &str =
    "This check did not run on TanStack Source CI, which holds no log for it. Open its url.";
const NO_RERUN: &str = "This check did not run on TanStack Source CI, so it cannot be re-run here.";

/// The terminal's colour codes, which CI logs keep.
static ANSI: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"\x1b\[[0-9;?]*[ -/]*[@-~]").ok());

#[derive(Deserialize)]
struct Step {
    lines: i64,
}

/// The run and job a check's address names on `host`.
fn job(url: &str, host: &str) -> Option<(String, String)> {
    let url = Url::parse(url).ok()?;
    if url.host_str() != Some(host) {
        return None;
    }
    let path = url.path();
    let path = path.strip_suffix('/').unwrap_or(path);
    let parts: Vec<&str> = path.split('/').collect();
    let [_, owner, repository, ci, run] = parts.as_slice() else {
        return None;
    };
    let is_run = run.len() >= 8 && run.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-');
    let named = owner.len() > 1 && owner.starts_with('@') && !repository.is_empty();
    if !(named && ci.eq_ignore_ascii_case("ci") && is_run) {
        return None;
    }
    let (_, job) = url.query_pairs().find(|(name, _)| name == "job")?;
    // A dot segment would take the address elsewhere.
    let job = (!matches!(job.as_ref(), "" | "." | "..")).then(|| job.into_owned())?;
    Some(((*run).to_owned(), job))
}

/// Sign-in and rate-limit failures fail the call, where it has started
/// nothing; the rest are one check's.
fn of_the_call(error: &ApiError) -> bool {
    matches!(
        error.reason,
        HostReason::Unauthenticated | HostReason::RateLimited
    )
}

/// The last `lines` lines of one job's log, and whether there were more.
async fn job_log(
    api: &Api,
    host: &str,
    logs: &str,
    lines: u64,
) -> Result<(String, bool), ApiError> {
    let read = async |from: i64, to: i64| {
        let path = format!("{logs}?from={from}&to={to}");
        let forge = Forge::TanStackSource;
        api.response(forge, host, &path, "text/plain").await
    };
    // The first line's answer names every step's line count, so the end is one
    // more read.
    let head = read(1, 1).await?;
    let steps = head.header("x-log-steps");
    let steps: Option<Vec<Step>> = steps.and_then(|steps| serde_json::from_str(steps).ok());
    let total = steps
        .iter()
        .flatten()
        .fold(0, |total: i64, step| total.saturating_add(step.lines));
    let wanted = i64::try_from(lines).unwrap_or(i64::MAX);
    let from = total.saturating_sub(wanted).saturating_add(1).max(1);
    let body = if total <= 1 {
        head.body
    } else {
        read(from, total).await?.body
    };
    let text = String::from_utf8_lossy(&body);
    let text = match ANSI.as_ref() {
        Some(ansi) => ansi.replace_all(&text, ""),
        None => text,
    };
    let lines = usize::try_from(lines).unwrap_or(usize::MAX);
    let (log, truncated) = tail(&text, lines);
    Ok((log.to_owned(), truncated || from > 1))
}

impl Listing {
    /// The checks of a TanStack Source pull request as they are now.
    async fn tanstack_fresh_checks(
        &self,
        api: &Api,
        repository: &Repository,
        number: u64,
    ) -> Result<Vec<Value>, ApiError> {
        let client = Client {
            api,
            host: &repository.host,
            repository: &repository.name,
        };
        let pull = client.pull(number).await?;
        let (checks, _) = client.checks(number, pull.head_sha.as_deref()).await?;
        Ok(checks)
    }

    /// `pullRequests.checkLogs` of a TanStack Source pull request; `None` for
    /// one on another forge.
    pub async fn tanstack_check_logs(&self, input: &Value) -> Option<Result<Value, Value>> {
        let (api, repository) = self.on_tanstack(input).await?;
        Some(self.tanstack_logs(api, &repository, input).await)
    }

    async fn tanstack_logs(
        &self,
        api: &Api,
        repository: &Repository,
        input: &Value,
    ) -> Result<Value, Value> {
        const OPERATION: &str = "checkLogs";
        let failed = |error: ApiError| unavailable(&error, OPERATION);
        let number = input["number"].as_u64().unwrap_or_default();
        let checks = self.tanstack_fresh_checks(api, repository, number);
        let checks = checks.await.map_err(failed)?;
        let named = input["check"].as_str();
        let chosen = selected(&checks, named, OPERATION).map_err(|no| no.0)?;
        let shown = if named.is_some() {
            chosen.len()
        } else {
            chosen.len().min(DEFAULT_CHECK_LOGS)
        };
        let lines = input["tailLines"].as_u64().unwrap_or(DEFAULT_TAIL_LINES);
        let host = &repository.host;
        let client = Client {
            api,
            host,
            repository: &repository.name,
        };
        let base = client.base().map_err(failed)?;
        // Made before the stream, so that the callers' futures stay `Send`.
        let reads: Vec<_> = chosen[..shown]
            .iter()
            .map(|check| {
                let named = check["url"].as_str().and_then(|url| job(url, host));
                let logs = named.map(|(run, job)| {
                    let (run, job) = (encode_component(&run), encode_component(&job));
                    format!("{base}/ci/runs/{run}/jobs/{job}/logs")
                });
                async move {
                    match logs {
                        Some(logs) => job_log(api, host, &logs, lines).await.map(Some),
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

    /// `pullRequests.rerunChecks` of a TanStack Source pull request; `None`
    /// for one on another forge.
    pub async fn tanstack_rerun_checks(&self, input: &Value) -> Option<Result<Value, Value>> {
        let (api, repository) = self.on_tanstack(input).await?;
        Some(self.tanstack_rerun(api, &repository, input).await)
    }

    async fn tanstack_rerun(
        &self,
        api: &Api,
        repository: &Repository,
        input: &Value,
    ) -> Result<Value, Value> {
        const OPERATION: &str = "rerunChecks";
        let failed = |error: ApiError| unavailable(&error, OPERATION);
        let number = input["number"].as_u64().unwrap_or_default();
        let checks = self.tanstack_fresh_checks(api, repository, number);
        let checks = checks.await.map_err(failed)?;
        let chosen = selected(&checks, input["check"].as_str(), OPERATION).map_err(|no| no.0)?;
        let client = Client {
            api,
            host: &repository.host,
            repository: &repository.name,
        };
        let base = client.base().map_err(failed)?;
        let located: Vec<(&Value, Option<String>)> = chosen
            .into_iter()
            .map(|check| {
                let named = check["url"].as_str();
                let named = named.and_then(|url| job(url, &repository.host));
                (check, named.map(|(run, _)| run))
            })
            .collect();
        // Checks of one run start it again once.
        let runs: IndexSet<&String> = located.iter().filter_map(|(_, run)| run.as_ref()).collect();
        let asked: Vec<_> = runs
            .into_iter()
            .map(|run| {
                let path = format!("{base}/ci/runs/{}/rerun", encode_component(run));
                async move {
                    let failed_only = json!({ "failedOnly": true });
                    let sent = client.send("POST", &path, Some(&failed_only)).await;
                    (run, sent)
                }
            })
            .collect();
        let asked: Vec<_> = stream::iter(asked).buffered(2).collect().await;
        // Once a run has started, or may have, the answer says which: a
        // failure of the whole call would not.
        let started = asked.iter().any(|(_, sent)| match sent {
            Ok(()) => true,
            Err(error) => error.unclear,
        });
        let mut outcomes = HashMap::new();
        for (run, sent) in asked {
            let why = match sent {
                Ok(()) => None,
                Err(error) if !started && of_the_call(&error) => return Err(failed(error)),
                Err(error) => Some(match unclear(&error) {
                    Some(said) => said.to_owned(),
                    None => error.detail,
                }),
            };
            outcomes.insert(run, why);
        }
        let results = located.iter().map(|(check, run)| {
            let detail = match run {
                Some(run) => outcomes.get(run).cloned().flatten(),
                None => Some(NO_RERUN.to_owned()),
            };
            json!({
                "name": check["name"],
                "rerun": detail.is_none(),
                "detail": detail,
            })
        });
        Ok(results.collect::<Vec<_>>().into())
    }
}

#[cfg(test)]
mod tests {
    use super::job;

    #[test]
    fn a_log_is_named_only_by_an_address_of_the_host() {
        const HOST: &str = "source.tanstack.com";
        let found = job(
            "https://source.tanstack.com/@a/b/ci/0123abcd-ef?job=test+%281%29",
            HOST,
        );
        assert_eq!(
            found,
            Some(("0123abcd-ef".to_owned(), "test (1)".to_owned()))
        );
        for url in [
            "https://elsewhere.example.test/@a/b/ci/0123abcd-ef?job=t",
            "https://source.tanstack.com/@a/b/ci/0123abcd-ef?job=..",
            "https://source.tanstack.com/@a/b/ci/0123abcd-ef",
            "https://source.tanstack.com/@a/b/ci/short?job=t",
            "https://source.tanstack.com/a/b/ci/0123abcd-ef?job=t",
            "not an address",
        ] {
            assert_eq!(job(url, HOST), None, "{url}");
        }
    }
}
