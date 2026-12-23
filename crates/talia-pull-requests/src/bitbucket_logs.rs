//! The logs of a Bitbucket pull request's checks and running their pipelines
//! again, which only the agents' tools ask for (`readCheckLogs` and
//! `rerunChecks` of `BitbucketPullRequestApi.ts`).
//!
//! A pipeline is started by one request that is not sent again.

use std::collections::HashMap;
use std::sync::LazyLock;

use futures_util::future::join;
use futures_util::{StreamExt, stream};
use indexmap::IndexMap;
use regex::Regex;
use serde_json::{Map, Value, json};
use url::Url;

use crate::bitbucket::waited_for;
use crate::bitbucket::{Bitbucket, BitbucketError};
use crate::bitbucket_page::{
    MAX_PAGES, pages, read_pull, repository_path, statuses_of, trimmed, unavailable,
};
use crate::check_logs::{DEFAULT_CHECK_LOGS, DEFAULT_TAIL_LINES, selected, tail};
use crate::github::Method;
use crate::list::{Listing, Repository};
use crate::remote::encode_component;

const STEPS_PAGE: usize = 100;
/// A pipeline keeps one log for each step; these many failed ones fit a reply.
const MAX_STEP_LOGS: usize = 3;
const LOG_MAX_BYTES: usize = 16 * 1024 * 1024;
const RESULT_ORIGIN: &str = "https://bitbucket.org";
const NOT_A_PIPELINE: &str =
    "This check does not link to a Bitbucket Pipelines run in this repository.";
const NO_STEP_LOG: &str = "Bitbucket holds no log for this step.";
const READ_DENIED: &str = "Your Bitbucket token can't read Pipelines. Use an API token with the read:pipeline:bitbucket scope, or an access token with Pipelines read access.";
const WRITE_DENIED: &str = "Your Bitbucket token can't run Pipelines. Use an API token with the write:pipeline:bitbucket scope, or an access token with Pipelines write access.";

/// Bitbucket links a run by its path, or in the fragment of
/// `addon/pipelines/home`.
static RESULT_LINK: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(
        r"^/([^/]+)/([^/]+)/(?:pipelines|addon/pipelines/home#!)/results/([1-9][0-9]*)(?:[/#]|$)",
    )
    .ok()
});

/// The pipeline a check links to.
struct Run {
    /// One per pipeline and status commit.
    key: String,
    build: String,
    commit: String,
}

/// The run of a check, when its link stays in this repository.
fn run_of(check: &Value, repository: &str) -> Option<Run> {
    let commit = check["nativeId"].as_str()?;
    let link = Url::parse(check["url"].as_str()?).ok()?;
    if link.origin().ascii_serialization() != RESULT_ORIGIN {
        return None;
    }
    let fragment = link.fragment().filter(|fragment| !fragment.is_empty());
    let path = match fragment {
        Some(fragment) => format!("{}#{fragment}", link.path()),
        None => link.path().to_owned(),
    };
    let found = RESULT_LINK.as_ref()?.captures(&path)?;
    let here = repository.split_once('/').is_some_and(|(workspace, slug)| {
        found[1].to_lowercase() == workspace.to_lowercase()
            && found[2].to_lowercase() == slug.to_lowercase()
    });
    here.then(|| Run {
        key: format!("{}:{commit}", &found[3]),
        build: found[3].to_owned(),
        commit: commit.to_owned(),
    })
}

/// Sign-in and rate-limit failures fail the call; any other is this check's,
/// and is said of it.
fn of_the_check<T>(
    read: Result<T, BitbucketError>,
    denied: &str,
    not_found: &str,
) -> Result<Result<T, String>, BitbucketError> {
    let error = match read {
        Ok(value) => return Ok(Ok(value)),
        Err(error) => error,
    };
    match error {
        BitbucketError::Refused {
            status: 403,
            credentialed: true,
        } => Ok(Err(denied.to_owned())),
        BitbucketError::Refused { .. }
        | BitbucketError::Status(429)
        | BitbucketError::Limited(_)
        | BitbucketError::Paused(_) => Err(error),
        BitbucketError::Secret(_) => Err(error),
        BitbucketError::Status(404) => Ok(Err(not_found.to_owned())),
        _ => Ok(Err(error.to_string())),
    }
}

struct Pipeline {
    uuid: String,
    /// The commit it built.
    commit: Option<String>,
    completed: bool,
    /// The body that starts it again; `None` when that would not repeat this
    /// run.
    again: Option<Value>,
}

/// The target "Run a pipeline" documents for each kind of pipeline, filled in
/// from one that ran. Bitbucket picks a branch's or tag's pipeline by the ref,
/// so only a custom one is named.
fn target_of(raw: &Value) -> Option<Value> {
    let commit = trimmed(&raw["commit"]["hash"])?;
    let selector = trimmed(&raw["selector"]["type"]);
    let pattern = trimmed(&raw["selector"]["pattern"]);
    let custom = pattern
        .filter(|_| selector == Some("custom"))
        .map(|pattern| json!({ "type": "custom", "pattern": pattern }));
    let kind = raw["type"].as_str()?;
    let mut target = match kind {
        "pipeline_pullrequest_target" => {
            let source = trimmed(&raw["source"])?;
            let destination = trimmed(&raw["destination"])?;
            let at = trimmed(&raw["destination_commit"]["hash"])?;
            let number = raw["pullrequest"]["id"].as_i64()?;
            let mut chosen = json!({ "type": selector? });
            if let Some(pattern) = pattern {
                chosen["pattern"] = json!(pattern);
            }
            return Some(json!({
                "type": kind,
                "source": source,
                "destination": destination,
                "destination_commit": { "hash": at },
                "commit": { "hash": commit },
                "pullrequest": { "id": number.to_string() },
                "selector": chosen,
            }));
        }
        "pipeline_ref_target" => json!({
            "type": kind,
            "ref_type": trimmed(&raw["ref_type"])?,
            "ref_name": trimmed(&raw["ref_name"])?,
            "commit": { "type": "commit", "hash": commit },
        }),
        "pipeline_commit_target" => {
            custom.as_ref()?;
            json!({ "type": kind, "commit": { "type": "commit", "hash": commit } })
        }
        _ => return None,
    };
    if let Some(custom) = custom {
        target["selector"] = custom;
    }
    Some(target)
}

fn pipeline(raw: &Value) -> Result<Pipeline, BitbucketError> {
    let unreadable = BitbucketError::Unreadable("getPipeline");
    let uuid = trimmed(&raw["uuid"]).ok_or(unreadable)?.to_owned();
    // A secured variable reads back empty, so a run that had variables cannot
    // be repeated.
    let target = (raw["has_variables"] != true)
        .then(|| target_of(&raw["target"]))
        .flatten();
    let state = trimmed(&raw["state"]["name"]);
    Ok(Pipeline {
        uuid,
        commit: trimmed(&raw["target"]["commit"]["hash"]).map(str::to_owned),
        completed: state.is_some_and(|state| state.to_uppercase() == "COMPLETED"),
        again: target.map(|target| {
            let mut body = Map::new();
            body.insert("target".to_owned(), target);
            Value::Object(body)
        }),
    })
}

/// A status's link is its poster's word, so the pipeline must have built the
/// status's commit.
async fn pipeline_of(
    api: &Bitbucket,
    path: &str,
    run: &Run,
) -> Result<Result<Pipeline, String>, BitbucketError> {
    let address = format!("{path}/pipelines/{}", run.build);
    let read = api.json(&address, "getPipeline").await;
    let read = read.and_then(|raw| pipeline(&raw));
    let missing = format!(
        "Bitbucket has no pipeline {} in this repository.",
        run.build
    );
    Ok(match of_the_check(read, READ_DENIED, &missing)? {
        Ok(found)
            if found
                .commit
                .as_ref()
                .is_some_and(|commit| commit.to_lowercase() == run.commit.to_lowercase()) =>
        {
            Ok(found)
        }
        Ok(_) => Err("This check links to a pipeline that built another commit.".to_owned()),
        Err(why) => Err(why),
    })
}

struct Step {
    uuid: String,
    name: String,
    /// Not of a step that is waiting, or that Bitbucket passed over.
    ran: bool,
    failed: bool,
}

fn step(raw: &Value) -> Option<Step> {
    let uuid = trimmed(&raw["uuid"])?.to_owned();
    let result = trimmed(&raw["state"]["result"]["name"]).map(str::to_uppercase);
    let result = result.as_deref();
    // Bitbucket dates a step it passed over too.
    let ran =
        trimmed(&raw["started_on"]).is_some() && !matches!(result, Some("NOT_RUN" | "SKIPPED"));
    Some(Step {
        uuid,
        name: trimmed(&raw["name"]).unwrap_or("Unnamed step").to_owned(),
        ran,
        // It sends results its API reference leaves out, so only its failures
        // count as one.
        failed: ran && matches!(result, Some("FAILED" | "ERROR")),
    })
}

/// A check's log, whether it was cut, and what there is to say of it.
type Log = (Option<String>, bool, Option<String>);

fn no_log(why: impl Into<String>) -> Log {
    (None, false, Some(why.into()))
}

async fn pipeline_log(
    api: &Bitbucket,
    path: &str,
    run: Option<Run>,
    tail_lines: usize,
) -> Result<Log, BitbucketError> {
    let Some(run) = run else {
        return Ok(no_log(NOT_A_PIPELINE));
    };
    let pipeline = match pipeline_of(api, path, &run).await? {
        Ok(pipeline) => pipeline,
        Err(why) => return Ok(no_log(why)),
    };
    let steps = format!(
        "{path}/pipelines/{}/steps",
        encode_component(&pipeline.uuid)
    );
    let first = format!("{steps}?pagelen={STEPS_PAGE}");
    let listed = pages(api, first, "listPipelineSteps", MAX_PAGES).await;
    let missing = "Bitbucket has no steps for this pipeline.";
    let listed = match of_the_check(listed, READ_DENIED, missing)? {
        Ok((pages, _)) => pages,
        Err(why) => return Ok(no_log(why)),
    };
    let listed: Vec<Step> = listed.iter().flatten().filter_map(step).collect();
    let failed: Vec<&Step> = listed.iter().filter(|step| step.failed).collect();
    // A check that is not failing has no failed step, so its last one stands
    // for it. A failed step is shown only while the tail has a line for it.
    let shown: Vec<&Step> = if failed.is_empty() {
        listed.iter().rfind(|step| step.ran).into_iter().collect()
    } else {
        let most = MAX_STEP_LOGS.min(tail_lines);
        failed.iter().copied().take(most).collect()
    };
    if shown.is_empty() {
        return Ok(no_log("No step of this pipeline has run."));
    }
    let lines = tail_lines / shown.len();
    let (mut logs, mut notes, mut truncated) = (Vec::new(), Vec::new(), false);
    for step in &shown {
        let address = format!("{steps}/{}/log", encode_component(&step.uuid));
        let read = api.log(&address, LOG_MAX_BYTES).await;
        let name = &step.name;
        let body = match of_the_check(read, READ_DENIED, NO_STEP_LOG)? {
            Ok(body) if !body.bytes.is_empty() => body,
            Ok(_) => {
                notes.push(format!("{name}: {NO_STEP_LOG}"));
                continue;
            }
            Err(why) => {
                notes.push(format!("{name}: {why}"));
                continue;
            }
        };
        let text = String::from_utf8_lossy(&body.bytes);
        // Bitbucket ends a finished step's log with a blank line, which would
        // take a line of the tail.
        let (log, cut) = tail(talia_prims::js::trim_end(&text), lines);
        logs.push(format!("Step: {name}\n{log}"));
        truncated |= cut || body.truncated;
        if body.truncated {
            notes.push(format!(
                "{name}: The log is too large; this is from its start."
            ));
        }
    }
    let unshown: Vec<&str> = failed
        .iter()
        .skip(shown.len())
        .map(|step| step.name.as_str())
        .collect();
    if !unshown.is_empty() {
        notes.push(format!("Failed steps not shown: {}.", unshown.join(", ")));
    }
    Ok((
        (!logs.is_empty()).then(|| logs.join("\n\n")),
        truncated,
        (!notes.is_empty()).then(|| notes.join(" ")),
    ))
}

/// `None` once the pipeline has started again, else why it did not.
async fn rerun_pipeline(
    api: &Bitbucket,
    path: &str,
    run: &Run,
) -> Result<Option<String>, BitbucketError> {
    let pipeline = match pipeline_of(api, path, run).await? {
        Ok(pipeline) => pipeline,
        Err(why) => return Ok(Some(why)),
    };
    if !pipeline.completed {
        let why = "This pipeline has not finished, so there is nothing to re-run.";
        return Ok(Some(why.to_owned()));
    }
    let Some(body) = pipeline.again else {
        let why = "Bitbucket's API cannot repeat this pipeline as it ran. Re-run it in Bitbucket.";
        return Ok(Some(why.to_owned()));
    };
    let address = format!("{path}/pipelines/");
    let started = api.send(Method::POST, &address, Some(&body)).await;
    let missing = "Bitbucket has no Pipelines for this repository.";
    Ok(of_the_check(started, WRITE_DENIED, missing)?.err())
}

/// The statuses of the pull request the call is about, as upstream reads them
/// for it: with the pull request itself.
async fn read_checks(
    api: &Bitbucket,
    repository: &Repository,
    number: u64,
) -> Result<Vec<Value>, BitbucketError> {
    let (pull, checks) = join(
        read_pull(api, &repository.name, number),
        statuses_of(api, &repository.name, number),
    )
    .await;
    pull?;
    checks
}

impl Listing {
    /// `pullRequests.checkLogs` of a Bitbucket pull request; `None` for one on
    /// another forge.
    pub async fn bitbucket_check_logs(&self, input: &Value) -> Option<Result<Value, Value>> {
        let (api, repository) = self.on_bitbucket(input).await?;
        Some(waited_for(check_logs(api, &repository, input)).await)
    }

    /// `pullRequests.rerunChecks` of a Bitbucket pull request; `None` for one
    /// on another forge.
    pub async fn bitbucket_rerun_checks(&self, input: &Value) -> Option<Result<Value, Value>> {
        let (api, repository) = self.on_bitbucket(input).await?;
        Some(waited_for(rerun_checks(api, &repository, input)).await)
    }
}

async fn check_logs(
    api: &Bitbucket,
    repository: &Repository,
    input: &Value,
) -> Result<Value, Value> {
    const OPERATION: &str = "checkLogs";
    let failed = |error: BitbucketError| unavailable(&error, OPERATION);
    let number = input["number"].as_u64().unwrap_or_default();
    let checks = read_checks(api, repository, number).await.map_err(failed)?;
    let named = input["check"].as_str();
    let chosen = selected(&checks, named, OPERATION).map_err(|no| no.0)?;
    let shown = if named.is_some() {
        chosen.len()
    } else {
        chosen.len().min(DEFAULT_CHECK_LOGS)
    };
    let lines = input["tailLines"].as_u64().unwrap_or(DEFAULT_TAIL_LINES);
    let lines = usize::try_from(lines).unwrap_or(usize::MAX);
    let path = repository_path(&repository.name).map_err(failed)?;
    // Made before the stream, so that the callers' futures stay `Send`.
    let reads: Vec<_> = chosen[..shown]
        .iter()
        .map(|check| pipeline_log(api, &path, run_of(check, &repository.name), lines))
        .collect();
    let read: Vec<_> = stream::iter(reads).buffered(4).collect().await;
    let mut logs = Vec::new();
    for (check, read) in chosen.iter().zip(read) {
        let (log, truncated, detail) = read.map_err(failed)?;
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

async fn rerun_checks(
    api: &Bitbucket,
    repository: &Repository,
    input: &Value,
) -> Result<Value, Value> {
    const OPERATION: &str = "rerunChecks";
    let failed = |error: BitbucketError| unavailable(&error, OPERATION);
    let number = input["number"].as_u64().unwrap_or_default();
    let checks = read_checks(api, repository, number).await.map_err(failed)?;
    let chosen = selected(&checks, input["check"].as_str(), OPERATION).map_err(|no| no.0)?;
    let path = repository_path(&repository.name).map_err(failed)?;
    // Checks that share a pipeline start it again once.
    let mut runs = IndexMap::new();
    let mut located = Vec::new();
    for check in chosen {
        let run = run_of(check, &repository.name);
        located.push((check, run.as_ref().map(|run| run.key.clone())));
        if let Some(run) = run {
            runs.entry(run.key.clone()).or_insert(run);
        }
    }
    let mut outcomes = HashMap::new();
    for (key, run) in &runs {
        let why = rerun_pipeline(api, &path, run).await.map_err(failed)?;
        outcomes.insert(key, why);
    }
    let results = located.into_iter().map(|(check, key)| {
        let detail = match &key {
            Some(key) => outcomes.get(key).cloned().flatten(),
            None => Some(NOT_A_PIPELINE.to_owned()),
        };
        json!({
            "name": check["name"],
            "rerun": detail.is_none(),
            "detail": detail,
        })
    });
    Ok(results.collect::<Vec<_>>().into())
}
