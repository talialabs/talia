//! The logs of a pull request's checks and running them again, which only the
//! agents' tools ask for (`checkLogs` and `rerunChecks` of
//! `PullRequestService.ts` and `GitHubPullRequestApi.ts`).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::LazyLock;
use std::time::Duration;

use futures_util::{StreamExt, stream};
use regex::Regex;
use serde_json::{Value, json};
use talia_prims::js;

use crate::act::{Refused, Target, refused};
use crate::github::{Context, GitHubError, Method, RestRequest};
use crate::list::Listing;

/// How many failing checks' logs one call reads: more would flood the agent's
/// context, and the rest stay a name away.
pub(crate) const DEFAULT_CHECK_LOGS: usize = 5;
pub(crate) const DEFAULT_TAIL_LINES: u64 = 200;
pub(crate) const CHECK_LOG_MAX_BYTES: usize = 16 * 1024 * 1024;
/// Keeps one minified or progress-bar line from filling the agent's context.
const LOG_TAIL_MAX_CHARS: usize = 32_000;
const NOT_A_JOB: &str = "This check is not a GitHub Actions job, so GitHub cannot re-run it.";
const ONE_JOB_AT_A_TIME: &str =
    "GitHub re-runs one job of a run at a time. Re-run this one after the other finishes.";

static JOB_URL: LazyLock<[Option<Regex>; 2]> = LazyLock::new(|| {
    [
        r"/runs/[0-9]+/jobs?/([0-9]+)(?:[/?#]|$)",
        r"^https://[^/]+/[^/]+/[^/]+/runs/([0-9]+)(?:[/?#]|$)",
    ]
    .map(|pattern| Regex::new(pattern).ok())
});

/// The job of a GitHub Actions check, from its run link or its job link.
pub(crate) fn job_id(url: Option<&str>) -> Option<&str> {
    let url = url?;
    JOB_URL.iter().flatten().find_map(|pattern| {
        let found = pattern.captures(url)?.get(1)?;
        Some(found.as_str())
    })
}

/// The last `lines` lines of a log, where a failure usually is, and whether
/// anything before them was left out.
pub(crate) fn tail(text: &str, lines: usize) -> (&str, bool) {
    let body = text.strip_suffix('\n').unwrap_or(text);
    let mut start = 0;
    if lines > 0
        && let Some((at, _)) = body.rmatch_indices('\n').nth(lines - 1)
    {
        start = at + 1;
    }
    let log = &body[start..];
    // The cap counts as JavaScript counts a string's length.
    let mut units = 0;
    for (at, character) in log.char_indices().rev() {
        units += character.len_utf16();
        if units > LOG_TAIL_MAX_CHARS {
            return (&log[at + character.len_utf8()..], true);
        }
    }
    (log, start > 0)
}

/// The checks a call is about: the one it names, else those that failed
/// (`selectChecks`).
pub(crate) fn selected<'a>(
    checks: &'a [Value],
    named: Option<&str>,
    operation: &str,
) -> Result<Vec<&'a Value>, Refused> {
    let name = |check: &'a Value| check["name"].as_str().unwrap_or_default();
    let Some(wanted) = named else {
        let failed =
            |check: &&Value| matches!(check["status"].as_str(), Some("failure" | "cancelled"));
        return Ok(checks.iter().filter(failed).collect());
    };
    let lower = js::to_lower_case(js::trim(wanted));
    let found: Vec<&Value> = checks
        .iter()
        .filter(|check| js::to_lower_case(name(check)) == lower)
        .collect();
    if found.is_empty() {
        let names: Vec<&str> = checks.iter().map(name).collect();
        let listed = if names.is_empty() {
            "none".to_owned()
        } else {
            names.join(", ")
        };
        let detail = format!("No check is named {wanted}. Checks: {listed}.");
        return Err(Refused::say(operation, detail));
    }
    Ok(found)
}

/// What a check's job answered about where it ran.
struct Located<'a> {
    check: &'a Value,
    job: Option<&'a str>,
    run: Option<u64>,
    detail: Option<String>,
}

/// An answer about one job that is the job's own, not the call's.
fn of_the_job(error: GitHubError) -> Result<String, GitHubError> {
    match &error {
        GitHubError::NotFound { .. } => Ok(error.within_repository()),
        GitHubError::Response { .. } => Ok(error.to_string()),
        _ => Err(error),
    }
}

impl Listing {
    /// The logs of the checks `input` asks about, from their ends.
    pub async fn check_logs(&self, input: &Value, checks: &[Value]) -> Result<Value, Value> {
        if let Some((glab, repository)) = self.on_gitlab(input).await {
            return self.gitlab_check_logs(glab, &repository, input).await;
        }
        self.origin_lacks("checkLogs", input).await?;
        let repository = self.addressed(input).await?;
        let target = Target::new("checkLogs", repository, input).map_err(|no| no.0)?;
        let named = input["check"].as_str();
        let chosen = selected(checks, named, "checkLogs").map_err(|no| no.0)?;
        let shown = if named.is_some() {
            chosen.len()
        } else {
            chosen.len().min(DEFAULT_CHECK_LOGS)
        };
        let lines = input["tailLines"].as_u64().unwrap_or(DEFAULT_TAIL_LINES);
        let lines = usize::try_from(lines).unwrap_or(usize::MAX);
        // Made before the stream: a closure in it would not be general enough
        // over the checks' lifetimes for the callers' `Send` futures.
        let reads: Vec<_> = chosen[..shown]
            .iter()
            .map(|check| self.check_log(&target, check, lines))
            .collect();
        let mut read: Vec<Value> = stream::iter(reads)
            .buffered(4)
            .collect::<Vec<_>>()
            .await
            .into_iter()
            .collect::<Result<_, _>>()
            .map_err(|error| refused("checkLogs")(error).0)?;
        read.extend(chosen[shown..].iter().map(|check| {
            json!({
                "name": check["name"],
                "url": check["url"],
                "log": null,
                "truncated": false,
                "detail": "Not read, to keep the reply short. Ask for this check by name.",
            })
        }));
        Ok(read.into())
    }

    async fn check_log(
        &self,
        target: &Target<'_>,
        check: &Value,
        lines: usize,
    ) -> Result<Value, GitHubError> {
        let answer = |log: Option<&str>, truncated: bool, detail: Option<String>| {
            json!({
                "name": check["name"],
                "url": check["url"],
                "log": log,
                "truncated": truncated,
                "detail": detail,
            })
        };
        let Some(job) = job_id(check["url"].as_str()) else {
            let detail = "This check is not a GitHub Actions job, so GitHub holds no log for it.";
            return Ok(answer(None, false, Some(detail.to_owned())));
        };
        let name = format!("{}/{}", target.owner, target.name);
        let mut request = RestRequest::get(format!("repos/{name}/actions/jobs/{job}/logs"));
        request.max_bytes = Some(CHECK_LOG_MAX_BYTES);
        request.timeout = Some(Duration::from_secs(60));
        let context = Context::new(&target.repository.host, "readCheckLog")
            .repository(&name)
            .interactive(true);
        // The log is a redirect to storage, which is not sent the credential.
        match self.github.rest(&context, request).await {
            Ok(response) => {
                let (log, cut) = tail(&response.body, lines);
                let capped = response
                    .truncated
                    .then(|| "The log is too large; this is from its start.".to_owned());
                Ok(answer(Some(log), cut || response.truncated, capped))
            }
            // Sign-in and rate-limit failures fail the call; the rest are this
            // check's.
            Err(error) => {
                let fallback = of_the_job(error)?;
                let why = self.without_log(target, &name, job, fallback).await?;
                Ok(answer(None, false, Some(why)))
            }
        }
    }

    /// Why a job has no log: it never started, or its log expired. Its check
    /// run, whose id a job's is, says which.
    async fn without_log(
        &self,
        target: &Target<'_>,
        name: &str,
        job: &str,
        fallback: String,
    ) -> Result<String, GitHubError> {
        let context = Context::new(&target.repository.host, "readCheckRun")
            .repository(name)
            .interactive(true);
        let read = async |path: String| {
            let request = RestRequest::get(path);
            self.github.rest(&context, request).await
        };
        let (run, annotations) = tokio::join!(
            read(format!("repos/{name}/check-runs/{job}")),
            read(format!(
                "repos/{name}/check-runs/{job}/annotations?per_page=50"
            )),
        );
        let mut answers = Vec::new();
        for answer in [run, annotations] {
            match answer {
                Ok(answer) => answers.push(answer.json()),
                Err(error) => {
                    of_the_job(error)?;
                    return Ok(fallback);
                }
            }
        }
        let [Some(run), Some(Value::Array(annotations))] = answers.as_slice() else {
            return Ok(fallback);
        };
        let concluded = run["conclusion"]
            .as_str()
            .filter(|it| !it.is_empty())
            .map(|it| format!("; it concluded {it}"))
            .unwrap_or_default();
        let mut said = vec![format!("GitHub returned no log for this job{concluded}.")];
        let output = &run["output"];
        said.extend(
            [&output["title"], &output["summary"]]
                .into_iter()
                .filter_map(Value::as_str)
                .map(str::to_owned),
        );
        said.extend(annotations.iter().map(|annotation| {
            let message = annotation["message"].as_str().unwrap_or_default();
            match annotation["annotation_level"].as_str() {
                Some(level) if !level.is_empty() => format!("{level}: {message}"),
                _ => message.to_owned(),
            }
        }));
        said.retain(|line| !js::trim(line).is_empty());
        Ok(said.join("\n"))
    }

    /// Which run a check's job is part of, or why it cannot run again.
    async fn locate<'a>(
        &self,
        root: &str,
        context: Context<'_>,
        check: &'a Value,
    ) -> Result<Located<'a>, GitHubError> {
        let mut located = Located {
            check,
            job: job_id(check["url"].as_str()),
            run: None,
            detail: None,
        };
        let Some(job) = located.job else {
            located.detail = Some(NOT_A_JOB.to_owned());
            return Ok(located);
        };
        let request = RestRequest::get(format!("{root}/jobs/{job}"));
        match self.github.rest(&context, request).await {
            Ok(response) => {
                located.run = response.json().and_then(|job| job["run_id"].as_u64());
                if located.run.is_none() {
                    located.detail = Some(NOT_A_JOB.to_owned());
                }
            }
            Err(error) => located.detail = Some(of_the_job(error)?),
        }
        Ok(located)
    }

    /// Runs the chosen jobs of one run again, and says of each why it does not.
    async fn rerun_run<'a>(
        &self,
        root: &str,
        context: &impl Fn(&'static str) -> Context<'a>,
        run: u64,
        jobs: Vec<&'a str>,
    ) -> Result<Vec<(&'a str, Option<String>)>, GitHubError> {
        let post = async |path: String| {
            let request = RestRequest::new(Method::POST, path);
            match self.github.rest(&context("rerunChecks"), request).await {
                Ok(_) => Ok(None),
                Err(error) => of_the_job(error).map(Some),
            }
        };
        let Some((&first, rest)) = jobs.split_first() else {
            return Ok(Vec::new());
        };
        // Re-running a run's failed jobs fits only when they are exactly the
        // selection.
        if !rest.is_empty() {
            let path = format!("{root}/runs/{run}/jobs?filter=latest&per_page=100");
            let request = RestRequest::get(path);
            let listed = self.github.rest(&context("readRunJobs"), request).await;
            let listed = match listed {
                Ok(response) => response.json(),
                Err(error) => {
                    of_the_job(error)?;
                    None
                }
            };
            let failed = failed_jobs(listed.as_ref());
            if failed.len() == jobs.len() && jobs.iter().all(|job| failed.contains(*job)) {
                let detail = post(format!("{root}/runs/{run}/rerun-failed-jobs")).await?;
                return Ok(jobs.iter().map(|job| (*job, detail.clone())).collect());
            }
        }
        let mut done = vec![(first, post(format!("{root}/jobs/{first}/rerun")).await?)];
        done.extend(
            rest.iter()
                .map(|job| (*job, Some(ONE_JOB_AT_A_TIME.to_owned()))),
        );
        Ok(done)
    }

    /// Runs the checks `input` asks about again, and says of each whether it
    /// does.
    pub async fn rerun_checks(&self, input: &Value, checks: &[Value]) -> Result<Value, Value> {
        if let Some((glab, repository)) = self.on_gitlab(input).await {
            return self.gitlab_rerun_checks(glab, &repository, input).await;
        }
        self.origin_lacks("rerunChecks", input).await?;
        let repository = self.addressed(input).await?;
        let target = Target::new("rerunChecks", repository, input).map_err(|no| no.0)?;
        let chosen = selected(checks, input["check"].as_str(), "rerunChecks").map_err(|no| no.0)?;
        let done = self.rerun(&target, &chosen).await;
        done.map_err(|error| refused("rerunChecks")(error).0)
    }

    async fn rerun(&self, target: &Target<'_>, chosen: &[&Value]) -> Result<Value, GitHubError> {
        let name = format!("{}/{}", target.owner, target.name);
        let root = format!("repos/{name}/actions");
        let context = |operation: &'static str| {
            Context::new(&target.repository.host, operation)
                .repository(&name)
                .interactive(true)
        };
        let locate = |check| self.locate(&root, context("readCheckJob"), check);
        let reads: Vec<_> = chosen.iter().copied().map(locate).collect();
        let located: Vec<_> = stream::iter(reads).buffered(4).collect().await;
        let located = located.into_iter().collect::<Result<Vec<_>, _>>()?;
        // GitHub refuses a second job re-run while the run re-runs, so a run's
        // jobs go together.
        let mut by_run: BTreeMap<u64, Vec<&str>> = BTreeMap::new();
        for entry in &located {
            if let (Some(run), Some(job)) = (entry.run, entry.job) {
                by_run.entry(run).or_default().push(job);
            }
        }
        let runs: Vec<_> = by_run
            .into_iter()
            .map(|(run, jobs)| self.rerun_run(&root, &context, run, jobs))
            .collect();
        let done: Vec<_> = stream::iter(runs).buffered(2).collect().await;
        let mut outcomes: HashMap<&str, Option<String>> = HashMap::new();
        for done in done {
            outcomes.extend(done?);
        }
        let results = located.into_iter().map(|entry| {
            let outcome = match entry.run {
                None => entry.detail,
                Some(_) => entry
                    .job
                    .and_then(|job| outcomes.get(job).cloned())
                    .flatten(),
            };
            json!({
                "name": entry.check["name"],
                "rerun": entry.run.is_some() && outcome.is_none(),
                "detail": outcome,
            })
        });
        Ok(results.collect::<Vec<_>>().into())
    }
}

/// The failed jobs of a run; none where its list is not all of them.
fn failed_jobs(listed: Option<&Value>) -> HashSet<String> {
    let Some(listed) = listed else {
        return HashSet::new();
    };
    let jobs = listed["jobs"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    let total = listed["total_count"].as_u64().unwrap_or_default();
    if total > jobs.len() as u64 {
        return HashSet::new();
    }
    jobs.iter()
        .filter(|job| {
            matches!(
                job["conclusion"].as_str(),
                Some("failure" | "cancelled" | "timed_out" | "startup_failure")
            )
        })
        .filter_map(|job| job["id"].as_u64())
        .map(|id| id.to_string())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{LOG_TAIL_MAX_CHARS, job_id, tail};

    #[test]
    fn a_log_is_cut_from_its_start_as_upstream_cuts_it() {
        assert_eq!(tail("a\nb\nc\n", 2), ("b\nc", true));
        assert_eq!(tail("a\nb\nc", 3), ("a\nb\nc", false));
        assert_eq!(tail("a\nb", 200), ("a\nb", false));
        let long = "é".repeat(LOG_TAIL_MAX_CHARS + 1);
        let (log, cut) = tail(&long, 1);
        assert_eq!((log.chars().count(), cut), (LOG_TAIL_MAX_CHARS, true));
        // A character of two UTF-16 units is not split.
        let pairs = format!("x{}", "😀".repeat(LOG_TAIL_MAX_CHARS / 2));
        assert_eq!(tail(&pairs, 1).0.chars().count(), LOG_TAIL_MAX_CHARS / 2);
    }

    #[test]
    fn a_check_names_its_job_in_either_link() {
        let base = "https://github.com/a/b";
        assert_eq!(
            job_id(Some(&format!("{base}/actions/runs/1/job/22"))),
            Some("22")
        );
        assert_eq!(job_id(Some(&format!("{base}/runs/33?x=1"))), Some("33"));
        assert_eq!(job_id(Some("https://ci.example.com/build/4")), None);
        assert_eq!(job_id(None), None);
    }
}
