//! A pipeline job's log and running it again, for the agents' tools
//! (`readCheckLogs` and `rerunChecks` of `GitLabPullRequestCli`). Only a build
//! GitLab itself names has either: another system's status may link to a page
//! that looks like one.

use futures_util::{StreamExt, stream};
use serde_json::{Value, json};

use crate::act::Refused;
use crate::check_logs::{
    CHECK_LOG_MAX_BYTES, DEFAULT_CHECK_LOGS, DEFAULT_TAIL_LINES, selected, tail,
};
use crate::detail::ref_key;
use crate::gitlab::{Glab, GlabError, encoded};
use crate::gitlab_act::failed;
use crate::gitlab_checks::check_rows;
use crate::list::{Listing, Repository};

/// How long the jobs a detail read named are taken for the page's.
const JOBS_TTL_MS: i64 = 15_000;
const NOT_A_JOB: &str = "This check does not identify a native GitLab job.";

fn number(text: &str) -> Option<&str> {
    let digits = !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit());
    (digits && !text.starts_with('0')).then_some(text)
}

/// The job a check is, as the API names it, from its `nativeId`
/// (`<project>/<job>`).
fn job_path(check: &Value) -> Option<String> {
    let (project, job) = check["nativeId"].as_str()?.split_once('/')?;
    Some(format!(
        "projects/{}/jobs/{}",
        number(project)?,
        number(job)?
    ))
}

/// A failure that is the job's own and not the call's.
fn of_the_job(error: GlabError, operation: &str) -> Result<String, Refused> {
    match error {
        GlabError::Failed | GlabError::NotFound => Ok("GitLab CLI command failed.".to_owned()),
        other => Err(failed(other, operation)),
    }
}

impl Listing {
    /// The merge request's checks with the job each build is, which a client
    /// is not told: those the detail read just named, or read now.
    async fn jobs_of(
        &self,
        glab: &Glab,
        repository: &Repository,
        input: &Value,
        operation: &str,
    ) -> Result<Vec<Value>, Value> {
        let number = input["number"].as_u64().unwrap_or_default();
        let key = ref_key("job checks", repository, number);
        if let Some(Value::Array(held)) = self.held(&key, JOBS_TTL_MS, JOBS_TTL_MS) {
            return Ok(held);
        }
        let unread = |error| failed(error, operation).0;
        let path = format!(
            "projects/{}/merge_requests/{number}?include_diverged_commits_count=true",
            encoded(&repository.name)
        );
        let raw = glab.api(&repository.root, &repository.host, &path).await;
        let raw = raw.map_err(unread)?;
        check_rows(glab, repository, number, &raw)
            .await
            .map_err(unread)
    }

    /// The logs of the jobs `input` asks about, from their ends.
    pub(crate) async fn gitlab_check_logs(
        &self,
        glab: &Glab,
        repository: &Repository,
        input: &Value,
    ) -> Result<Value, Value> {
        let checks = self.jobs_of(glab, repository, input, "checkLogs").await?;
        let named = input["check"].as_str();
        let chosen = selected(&checks, named, "checkLogs").map_err(|no| no.0)?;
        let shown = match named {
            Some(_) => chosen.len(),
            None => chosen.len().min(DEFAULT_CHECK_LOGS),
        };
        let lines = input["tailLines"].as_u64().unwrap_or(DEFAULT_TAIL_LINES);
        let lines = usize::try_from(lines).unwrap_or(usize::MAX);
        let reads: Vec<_> = chosen[..shown]
            .iter()
            .map(|check| job_log(glab, repository, check, lines))
            .collect();
        let read: Vec<Result<Value, Refused>> = stream::iter(reads).buffered(4).collect().await;
        let mut logs = read
            .into_iter()
            .collect::<Result<Vec<_>, _>>()
            .map_err(|no| no.0)?;
        logs.extend(chosen[shown..].iter().map(|check| {
            json!({
                "name": check["name"],
                "url": check["url"],
                "log": null,
                "truncated": false,
                "detail": "Not read, to keep the reply short. Ask for this check by name.",
            })
        }));
        Ok(Value::Array(logs))
    }

    /// Runs the jobs of the checks `input` asks about again, each once.
    pub(crate) async fn gitlab_rerun_checks(
        &self,
        glab: &Glab,
        repository: &Repository,
        input: &Value,
    ) -> Result<Value, Value> {
        let checks = self.jobs_of(glab, repository, input, "rerunChecks").await?;
        let named = input["check"].as_str();
        let chosen = selected(&checks, named, "rerunChecks").map_err(|no| no.0)?;
        let mut done: Vec<(String, Option<String>)> = Vec::new();
        let mut answers = Vec::new();
        for check in chosen {
            let path = job_path(check);
            let detail = match path {
                None => Some(NOT_A_JOB.to_owned()),
                Some(path) => match done.iter().find(|(known, _)| *known == path) {
                    Some((_, detail)) => detail.clone(),
                    None => {
                        let retry = format!("{path}/retry");
                        let args = ["api", retry.as_str(), "--method", "POST"];
                        let (root, host) = (&repository.root, &repository.host);
                        let detail = match glab.command(root, host, &args, None).await {
                            Ok(_) => None,
                            Err(error) => {
                                Some(of_the_job(error, "rerunChecks").map_err(|no| no.0)?)
                            }
                        };
                        done.push((path, detail.clone()));
                        detail
                    }
                },
            };
            answers.push(json!({
                "name": check["name"],
                "rerun": detail.is_none(),
                "detail": detail,
            }));
        }
        Ok(Value::Array(answers))
    }
}

async fn job_log(
    glab: &Glab,
    repository: &Repository,
    check: &Value,
    lines: usize,
) -> Result<Value, Refused> {
    let answer = |log: Option<&str>, truncated: bool, detail: Option<&str>| {
        json!({
            "name": check["name"],
            "url": check["url"],
            "log": log,
            "truncated": truncated,
            "detail": detail,
        })
    };
    let Some(path) = job_path(check) else {
        return Ok(answer(None, false, Some(NOT_A_JOB)));
    };
    let trace = format!("{path}/trace");
    let args = ["api", trace.as_str()];
    let (root, host) = (&repository.root, &repository.host);
    match glab.start_of(root, host, &args, CHECK_LOG_MAX_BYTES).await {
        Ok((log, false)) if log.is_empty() => Ok(answer(
            None,
            false,
            Some("GitLab returned an empty log for this job."),
        )),
        Ok((log, cut)) => {
            let (end, shorter) = tail(&log, lines);
            let note = cut.then_some("The log is too large; this is from its start.");
            Ok(answer(Some(end), shorter || cut, note))
        }
        Err(error) => {
            let detail = of_the_job(error, "checkLogs")?;
            Ok(answer(None, false, Some(&detail)))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_job_is_one_gitlab_names_not_one_a_link_looks_like() {
        let named = |check: Value| job_path(&check);
        assert_eq!(
            named(json!({ "nativeId": "7/12" })).as_deref(),
            Some("projects/7/jobs/12")
        );
        assert_eq!(named(json!({ "nativeId": "7/.." })), None);
        assert_eq!(named(json!({ "nativeId": "7/12/retry" })), None);
        let page = "https://gitlab.com/acme/group/app/-/jobs/12";
        assert_eq!(named(json!({ "url": page })), None);
    }
}
