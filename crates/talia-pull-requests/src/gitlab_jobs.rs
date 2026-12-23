//! A pipeline job's log and running it again, for the agents' tools
//! (`readCheckLogs` and `rerunChecks` of `GitLabPullRequestCli`).

use futures_util::{StreamExt, stream};
use serde_json::{Value, json};

use crate::act::Refused;
use crate::check_logs::{
    CHECK_LOG_MAX_BYTES, DEFAULT_CHECK_LOGS, DEFAULT_TAIL_LINES, selected, tail,
};
use crate::gitlab::{Glab, GlabError, encoded};
use crate::gitlab_act::failed;
use crate::list::{Listing, Repository};

const NOT_A_JOB: &str = "This check does not identify a native GitLab job.";

fn number(text: &str) -> Option<&str> {
    let digits = !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit());
    (digits && !text.starts_with('0')).then_some(text)
}

/// The job a check is, as the API names it: from its `nativeId`
/// (`<project>/<job>`), or from the page of the job on the repository's host.
fn job_path(check: &Value, host: &str) -> Option<String> {
    if let Some((project, job)) = check["nativeId"].as_str().and_then(|id| id.split_once('/')) {
        return Some(format!(
            "projects/{}/jobs/{}",
            number(project)?,
            number(job)?
        ));
    }
    let url = url::Url::parse(check["url"].as_str()?).ok()?;
    let on = match url.port() {
        Some(port) => format!("{}:{port}", url.host_str()?),
        None => url.host_str()?.to_owned(),
    };
    if !on.eq_ignore_ascii_case(host) {
        return None;
    }
    let (project, job) = url.path().strip_prefix('/')?.split_once("/-/jobs/")?;
    Some(format!(
        "projects/{}/jobs/{}",
        encoded(project),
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
    /// The logs of the jobs `input` asks about, from their ends.
    pub(crate) async fn gitlab_check_logs(
        &self,
        glab: &Glab,
        repository: &Repository,
        input: &Value,
        checks: &[Value],
    ) -> Result<Value, Value> {
        let named = input["check"].as_str();
        let chosen = selected(checks, named, "checkLogs").map_err(|no| no.0)?;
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
        checks: &[Value],
    ) -> Result<Value, Value> {
        let chosen = selected(checks, input["check"].as_str(), "rerunChecks").map_err(|no| no.0)?;
        let mut done: Vec<(String, Option<String>)> = Vec::new();
        let mut answers = Vec::new();
        for check in chosen {
            let path = job_path(check, &repository.host);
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
    let Some(path) = job_path(check, &repository.host) else {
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
    fn a_job_is_named_by_its_page_on_the_repositorys_host_alone() {
        let page = |url: &str| job_path(&json!({ "url": url }), "gitlab.com");
        assert_eq!(
            page("https://gitlab.com/acme/group/app/-/jobs/12").as_deref(),
            Some("projects/acme%2Fgroup%2Fapp/jobs/12")
        );
        assert_eq!(page("https://evil.example/acme/app/-/jobs/12"), None);
        assert_eq!(page("https://gitlab.com/acme/app/-/pipelines/12"), None);
        assert_eq!(page("https://gitlab.com/acme/app/-/jobs/12/../../.."), None);
        let native = json!({ "nativeId": "7/12", "url": null });
        assert_eq!(
            job_path(&native, "gitlab.com").as_deref(),
            Some("projects/7/jobs/12")
        );
        assert_eq!(job_path(&json!({ "nativeId": "7/.." }), "gitlab.com"), None);
    }
}
