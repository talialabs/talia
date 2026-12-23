//! A merge request's head pipeline as its checks (`gitLabMergeRequestJson.ts`
//! and `GitLabPullRequestCli.ts`): one check a job, or what less GitLab tells,
//! and the cheap fingerprint a watch reads between its reads.

use serde_json::{Value, json};

use crate::answers::About;
use crate::detail::{ref_key, trimmed};
use crate::gitlab::{Glab, GlabError, encoded};
use crate::list::{Listing, Repository};
use crate::summary::{ReadFailure, Reason};
use crate::watch::watcher::Fingerprint;

/// How long checks stand, counted from when they were read.
const CHECKS_TTL_MS: i64 = 15_000;
/// GitLab's largest page.
const PAGE: usize = 100;
/// Where GitLab's connection `count` stops.
const JOB_COUNT_LIMIT: u64 = 1_000;

const STAGES_QUERY: &str = "query($fullPath: ID!, $iid: String!) {
  project(fullPath: $fullPath) {
    mergeRequest(iid: $iid) {
      headPipeline {
        path
        project { id }
        stages(first: 100) {
          nodes {
            name
            status
            detailedStatus { label detailsPath }
            jobs(first: 100) {
              nodes {
                id name status allowFailure retried webPath detailedStatus { label detailsPath }
                downstreamPipeline { status path }
              }
              pageInfo { hasNextPage }
            }
          }
          pageInfo { hasNextPage }
        }
      }
    }
  }
}";

const FINGERPRINT_QUERY: &str = "query($fullPath: ID!, $iid: String!) {
  project(fullPath: $fullPath) {
    mergeRequest(iid: $iid) {
      state mergeStatusEnum detailedMergeStatus conflicts diffHeadSha
      userPermissions { updateMergeRequest }
      headPipeline {
        id status
        succeeded: jobs(retried: false, statuses: [SUCCESS]) { count }
        failed: jobs(retried: false, statuses: [FAILED]) { count }
        stopped: jobs(retried: false, statuses: [CANCELED, SKIPPED]) { count }
        jobs(jobKind: BRIDGE, retried: false, first: 100) {
          pageInfo { hasNextPage }
          nodes { name status downstreamPipeline { id status } }
        }
      }
      userNotesCount
      notes(filter: ONLY_COMMENTS, last: 100) {
        nodes { lastEditedAt lastEditedBy { username } resolved }
      }
    }
  }
}";

/// `toPipelineStatus`: a status GitLab adds reads as still running.
fn status(value: Option<&str>) -> &'static str {
    let value = value.map(|value| talia_prims::js::trim(value).to_lowercase());
    match value.as_deref() {
        Some("success") => "success",
        Some("failed") => "failure",
        Some("canceled" | "canceling") => "cancelled",
        Some("skipped") => "skipped",
        Some("manual") => "neutral",
        _ => "pending",
    }
}

/// `toChecksState`: what a listed merge request's pipeline says as a whole.
pub(crate) fn checks_state(pipeline: Option<&str>) -> Option<&'static str> {
    match status(Some(pipeline?)) {
        "success" => Some("passing"),
        "failure" | "cancelled" => Some("failing"),
        "pending" => Some("pending"),
        _ => None,
    }
}

/// GitLab passes a pipeline with warnings when a job that may fail did.
fn allowed(status: &'static str, job: &Value) -> &'static str {
    match status {
        "failure" | "cancelled" if *job == Value::Bool(true) => "neutral",
        status => status,
    }
}

fn check(name: &str, status: &str, description: Option<&str>, url: Option<String>) -> Value {
    json!({ "name": name, "status": status, "description": description, "url": url })
}

/// The id of `gid://gitlab/<kind>/<id>`.
fn gid<'a>(value: &'a Value, kind: &str) -> Option<&'a str> {
    let id = value
        .as_str()?
        .strip_prefix("gid://gitlab/")?
        .strip_prefix(kind)?
        .strip_prefix('/')?;
    let digits = id.bytes().all(|byte| byte.is_ascii_digit());
    (digits && !id.is_empty() && !id.starts_with('0')).then_some(id)
}

/// GitLab's job pages are paths; another system's status carries its own link.
fn link(origin: &str, path: Option<&str>) -> Option<String> {
    let path = path?;
    if path.starts_with("https://") || path.starts_with("http://") {
        return Some(path.to_owned());
    }
    path.starts_with('/').then(|| format!("{origin}{path}"))
}

/// The head pipeline as one check a job, named after its stage
/// (`decodePipelineStageChecksJson`). A stage whose jobs were not all listed
/// is one check. `None` where there are no stages, or not all of them.
fn stage_checks(answer: &Value, origin: &str) -> Option<Vec<Value>> {
    if answer["errors"]
        .as_array()
        .is_some_and(|errors| !errors.is_empty())
    {
        return None;
    }
    let pipeline = &answer["data"]["project"]["mergeRequest"]["headPipeline"];
    let stages = &pipeline["stages"];
    // Any stage left out could be the failed one, so a partial list is no list.
    if stages["pageInfo"]["hasNextPage"] == true {
        return None;
    }
    let project = gid(&pipeline["project"]["id"], "Project");
    let mut checks = Vec::new();
    for stage in stages["nodes"].as_array()? {
        let name = trimmed(&stage["name"])?;
        let jobs = stage["jobs"]["nodes"]
            .as_array()
            .map_or(&[][..], Vec::as_slice);
        let whole = !jobs.is_empty()
            && stage["jobs"]["pageInfo"]["hasNextPage"] != true
            && jobs.iter().all(|job| trimmed(&job["name"]).is_some());
        if !whole {
            let shown = &stage["detailedStatus"];
            let path = trimmed(&shown["detailsPath"]).or_else(|| trimmed(&pipeline["path"]));
            checks.push(check(
                name,
                status(stage["status"].as_str()),
                trimmed(&shown["label"]),
                link(origin, path),
            ));
            continue;
        }
        for job in jobs.iter().filter(|job| job["retried"] != true) {
            // A job that started a pipeline says what that pipeline does.
            let downstream = Some(&job["downstreamPipeline"]).filter(|it| it.is_object());
            let said = downstream.map_or(&job["status"], |it| &it["status"]);
            let shown = &job["detailedStatus"];
            let (description, path) = match downstream {
                Some(it) => (Some("Downstream pipeline"), trimmed(&it["path"])),
                None => (
                    trimmed(&shown["label"]),
                    trimmed(&shown["detailsPath"]).or_else(|| trimmed(&job["webPath"])),
                ),
            };
            let mut row = check(
                &format!("{name} / {}", trimmed(&job["name"])?),
                allowed(status(said.as_str()), &job["allowFailure"]),
                description,
                link(origin, path),
            );
            // Only a build has a log and can be run again.
            if let (None, Some(project), Some(job)) =
                (downstream, project, gid(&job["id"], "Ci::Build"))
            {
                row["nativeId"] = json!(format!("{project}/{job}"));
            }
            checks.push(row);
        }
    }
    (!checks.is_empty()).then_some(checks)
}

/// The pipelines a pipeline's jobs started (`decodeTriggerJobChecksJson`),
/// which the head pipeline does not fail with.
fn trigger_checks(jobs: &[Value]) -> impl Iterator<Item = Value> {
    jobs.iter().filter_map(|job| {
        let name = trimmed(&job["name"])?;
        let downstream = Some(&job["downstream_pipeline"]).filter(|it| it.is_object())?;
        Some(check(
            name,
            allowed(status(downstream["status"].as_str()), &job["allow_failure"]),
            Some("Downstream pipeline"),
            trimmed(&downstream["web_url"]).map(str::to_owned),
        ))
    })
}

/// A read GitLab could not answer leaves what there is; a `glab` that cannot
/// be used fails.
fn when_answered(read: Result<Value, GlabError>) -> Result<Option<Value>, GlabError> {
    match read {
        Ok(answer) => Ok(Some(answer)),
        Err(error @ (GlabError::Missing | GlabError::SignedOut)) => Err(error),
        Err(_) => Ok(None),
    }
}

fn failure(error: GlabError, operation: &'static str) -> ReadFailure {
    ReadFailure {
        reason: match error {
            GlabError::Missing => Reason::MissingTool,
            GlabError::SignedOut => Reason::Unauthenticated,
            GlabError::NotFound => Reason::NotFound,
            _ => Reason::Failed,
        },
        detail: error.to_string(),
        operation,
    }
}

/// The checks of the merge request `raw`, as REST reads it. A check of a
/// build also carries `nativeId` (`<project>/<job>`), which goes to no client.
pub(crate) async fn check_rows(
    glab: &Glab,
    repository: &Repository,
    number: u64,
    raw: &Value,
) -> Result<Vec<Value>, GlabError> {
    let pipeline = &raw["head_pipeline"];
    if !pipeline.is_object() {
        return Ok(Vec::new());
    }
    let mut checks = vec![check(
        "Pipeline",
        status(pipeline["status"].as_str()),
        trimmed(&pipeline["source"]),
        trimmed(&pipeline["web_url"]).map(str::to_owned),
    )];
    let (Some(id), Some(project)) = (pipeline["id"].as_i64(), pipeline["project_id"].as_i64())
    else {
        return Ok(checks);
    };
    let (root, host) = (repository.root.as_str(), repository.host.as_str());
    let url = trimmed(&raw["web_url"]).and_then(|url| url::Url::parse(url).ok());
    if let Some(url) = url {
        let variables = json!({ "fullPath": repository.name, "iid": number.to_string() });
        let answer = glab.graphql(root, host, STAGES_QUERY, variables).await;
        let origin = url.origin().ascii_serialization();
        let stages = when_answered(answer)?.and_then(|answer| stage_checks(&answer, &origin));
        if let Some(stages) = stages {
            return Ok(stages);
        }
    }
    // A fork's pipeline is the source project's.
    let path = format!("projects/{project}/pipelines/{id}/bridges?per_page={PAGE}");
    let bridges = when_answered(glab.api(root, host, &path).await)?;
    // A full page may have left out the one that failed.
    let bridges = bridges.as_ref().and_then(Value::as_array);
    if let Some(bridges) = bridges.filter(|bridges| bridges.len() < PAGE) {
        checks.extend(trigger_checks(bridges));
    }
    Ok(checks)
}

/// The checks as a client gets them.
pub(crate) fn shown(mut checks: Vec<Value>) -> Vec<Value> {
    for check in &mut checks {
        if let Some(fields) = check.as_object_mut() {
            fields.shift_remove("nativeId");
        }
    }
    checks
}

/// `decodeMergeRequestWatchFingerprintJson`; `Ok(None)` where GitLab shows no
/// merge request.
fn fingerprint(answer: &Value) -> Result<Option<Fingerprint>, GlabError> {
    let project = answer["data"].get("project").ok_or(GlabError::Unreadable)?;
    let mr = &project["mergeRequest"];
    if mr.is_null() {
        return Ok(None);
    }
    let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
    let number = |value: &Value| value.as_u64().map(|n| n.to_string()).unwrap_or_default();
    let (Some(state), Some(conflicts), Some(may_update), Some(notes)) = (
        mr["state"].as_str(),
        mr["conflicts"].as_bool(),
        mr["userPermissions"]["updateMergeRequest"].as_bool(),
        mr["notes"]["nodes"].as_array(),
    ) else {
        return Err(GlabError::Unreadable);
    };
    let edited = notes
        .iter()
        .filter(|note| note["resolved"] != true)
        .filter(|note| trimmed(&note["lastEditedBy"]["username"]).is_some())
        .filter_map(|note| trimmed(&note["lastEditedAt"]))
        .max()
        .unwrap_or_default();
    let pipeline = &mr["headPipeline"];
    let counts = ["succeeded", "failed", "stopped"].map(|each| pipeline[each]["count"].as_u64());
    let jobs = &pipeline["jobs"];
    // Past a capped count or the first page, a job can settle unseen.
    let sees_every_job = jobs["pageInfo"]["hasNextPage"] != true
        && counts.iter().flatten().all(|n| *n <= JOB_COUNT_LIMIT);
    let mut bridges: Vec<String> = jobs["nodes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|job| !job.is_null())
        .map(|job| {
            let downstream = &job["downstreamPipeline"];
            [
                &job["name"],
                &job["status"],
                &downstream["id"],
                &downstream["status"],
            ]
            .map(text)
            .join(":")
        })
        .collect();
    bridges.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
    let merge_status = text(&mr["mergeStatusEnum"]);
    let settled = matches!(merge_status.as_str(), "CAN_BE_MERGED" | "CANNOT_BE_MERGED");
    Ok(Some(Fingerprint {
        status: [
            state.to_owned(),
            merge_status.clone(),
            text(&mr["detailedMergeStatus"]),
            conflicts.to_string(),
            text(&mr["diffHeadSha"]),
            text(&pipeline["id"]),
            text(&pipeline["status"]),
            counts
                .map(|n| n.map(|n| n.to_string()).unwrap_or_default())
                .join("/"),
            bridges.join(","),
        ]
        .join(" "),
        remarks: [number(&mr["userNotesCount"]), edited.to_owned()].join(" "),
        // Only a detail read asks GitLab whether it can still be merged, and
        // only for who may update it: theirs go on until it says.
        covers_detail: sees_every_job && (conflicts || !may_update || settled),
    }))
}

impl Listing {
    /// `pullRequests.checks` of a merge request: its state and its checks.
    pub(crate) async fn gitlab_checks(
        &self,
        glab: &Glab,
        repository: &Repository,
        number: u64,
    ) -> Result<Value, ReadFailure> {
        let key = ref_key("checks", repository, number);
        if let Some(held) = self.held(&key, CHECKS_TTL_MS, CHECKS_TTL_MS) {
            return Ok(held);
        }
        let at = self.clock.now_millis();
        let path = format!(
            "projects/{}/merge_requests/{number}?include_diverged_commits_count=true",
            encoded(&repository.name)
        );
        let failed = |error| failure(error, "checks");
        let raw = glab.api(&repository.root, &repository.host, &path).await;
        let raw = raw.map_err(failed)?;
        let checks = check_rows(glab, repository, number, &raw).await;
        let checks = shown(checks.map_err(failed)?);
        let state = crate::gitlab_page::state(&raw);
        let answer = json!({ "observedAt": at, "state": state, "checks": checks });
        self.hold_about(key, About::of(repository, number), answer.clone());
        Ok(answer)
    }

    /// What a watch of a merge request reads to see whether anything moved.
    pub(crate) async fn gitlab_fingerprint(
        &self,
        glab: &Glab,
        repository: &Repository,
        number: u64,
    ) -> Result<Option<Fingerprint>, ReadFailure> {
        let variables = json!({ "fullPath": repository.name, "iid": number.to_string() });
        let answer = glab
            .graphql(
                &repository.root,
                &repository.host,
                FINGERPRINT_QUERY,
                variables,
            )
            .await;
        answer
            .and_then(|answer| fingerprint(&answer))
            .map_err(|error| failure(error, "watchFingerprint"))
    }
}
