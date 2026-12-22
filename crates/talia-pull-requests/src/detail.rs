//! `pullRequests.detail` on GitHub (`PullRequestService.detail`,
//! `GitHubPullRequestApi.getPullRequestDetail`, `toPullRequestCore`).

use futures_util::future::join;
use serde_json::{Map, Value, json};

use crate::github::{Context, GitHubError, GraphQlRequest, RestRequest, rows};
use crate::list::{Listing, Repository};
use crate::summary::{ReadFailure, Reason};

const DETAIL_TTL_MS: i64 = 60_000;
const MERGED_DETAIL_TTL_MS: i64 = 10 * 60_000;
/// Runs a person could approve before the list of them is not to be trusted.
const APPROVAL_LIMIT: usize = 1_000;
const UNFINISHED: [&str; 5] = ["requested", "queued", "pending", "waiting", "in_progress"];

/// What this server can do with a pull request on GitHub.
fn capabilities() -> Value {
    json!({
        "diff": true,
        "comment": true,
        "actions": crate::list::ACTIONS,
        "mergeMethods": ["merge", "squash", "rebase"],
        "deleteBranch": true,
        "updateMethods": ["merge", "rebase"],
        "search": true,
        "reactions": true,
        "mentions": true,
        "referenceSigils": ["#"],
        "viewedFiles": "host",
        "review": {
            "inlineComment": true,
            "rangeComment": true,
            "reply": true,
            "resolve": true,
            "verdicts": ["comment", "approve", "request-changes"],
        },
        "reviewers": { "request": true, "listCandidates": true, "searchCandidates": true },
        "edit": { "changeRequest": true, "comment": true, "maintainerEdits": true },
        "artifacts": true,
        "stacks": true,
        "stackActions": true,
        "stackAutoMerge": true,
        "labels": true,
        "checksAlwaysReport": true,
        "withheldFileDiff": true,
    })
}

pub(crate) fn trimmed(value: &Value) -> Option<&str> {
    let text = talia_prims::js::trim(value.as_str()?);
    (!text.is_empty()).then_some(text)
}

pub(crate) fn nodes(value: &Value) -> impl Iterator<Item = &Value> {
    let nodes = value["nodes"].as_array();
    nodes.into_iter().flatten().filter(|node| !node.is_null())
}

pub(crate) fn can_write(permission: &Value, also: &[&str]) -> bool {
    match permission {
        Value::Null => true,
        _ => trimmed(permission).is_some_and(|permission| {
            let permission = permission.to_uppercase();
            ["ADMIN", "MAINTAIN", "WRITE"].contains(&permission.as_str())
                || also.contains(&permission.as_str())
        }),
    }
}

fn check_status(raw: &Value) -> &'static str {
    let status = raw["status"].as_str().map(|s| s.trim().to_uppercase());
    if status.is_some_and(|status| !status.is_empty() && status != "COMPLETED") {
        return "pending";
    }
    let conclusion = raw["conclusion"].as_str().or(raw["state"].as_str());
    match conclusion
        .unwrap_or_default()
        .trim()
        .to_uppercase()
        .as_str()
    {
        "SUCCESS" => "success",
        "ACTION_REQUIRED" => "action-required",
        "FAILURE" | "ERROR" | "TIMED_OUT" | "STARTUP_FAILURE" => "failure",
        "CANCELLED" => "cancelled",
        "SKIPPED" => "skipped",
        "PENDING" | "EXPECTED" => "pending",
        _ => "neutral",
    }
}

/// When a check last said something, to tell the newer of two apart.
fn moment(raw: &Value) -> Option<(i64, &str)> {
    let real = |key: &str| trimmed(&raw[key]).filter(|at| *at != "0001-01-01T00:00:00Z");
    let at = real("completedAt").or_else(|| real("startedAt"))?;
    let millis = talia_prims::DateTimeUtc::parse(at).map_or(0, |at| at.millis());
    Some((millis, at))
}

struct Entry<'a> {
    workflow: &'a str,
    name: &'a str,
    status: &'static str,
    /// `None` is older than any moment, a pending check newer than all.
    at: Option<(i64, &'a str)>,
    check: Value,
}

/// `toChecks`: one row per check of each workflow, the failures first.
fn checks(contexts: &[&Value]) -> Vec<Value> {
    let run = |check: &Value| {
        let run = &check["checkSuite"]["workflowRun"];
        let workflow = run["workflow"]["id"].as_str()?;
        let event = run["event"].as_str()?;
        Some((
            format!("{workflow} {event}"),
            run["runNumber"].as_i64()?,
            event.to_owned(),
        ))
    };
    let of_pull_request = |event: &str| matches!(event, "pull_request" | "pull_request_target");
    let mut newest: std::collections::HashMap<String, i64> = Default::default();
    for check in contexts {
        let Some((lineage, number, event)) = run(check) else {
            continue;
        };
        if !of_pull_request(&event) {
            continue;
        }
        let named = format!("{lineage} {}", trimmed(&check["name"]).unwrap_or_default());
        for key in [lineage, named] {
            let held = newest.entry(key).or_insert(number);
            *held = (*held).max(number);
        }
    }

    let mut kept: Vec<Entry<'_>> = Vec::new();
    for check in contexts {
        let Some(name) = trimmed(&check["name"]).or_else(|| trimmed(&check["context"])) else {
            continue;
        };
        let status = check_status(check);
        // A newer run of a workflow replaces the cancelled checks of an older one.
        if status == "cancelled"
            && let Some((lineage, number, _)) = run(check)
        {
            let replaced_by = if check["isRequired"] == true {
                format!("{lineage} {name}")
            } else {
                lineage
            };
            if newest
                .get(&replaced_by)
                .is_some_and(|newest| number < *newest)
            {
                continue;
            }
        }
        let url = trimmed(&check["detailsUrl"]).or_else(|| trimmed(&check["targetUrl"]));
        let mut shown = json!({
            "name": name,
            "status": status,
            "description": trimmed(&check["description"]),
            "url": url,
        });
        if let Some(required) = check["isRequired"].as_bool() {
            shown["required"] = json!(required);
        }
        let entry = Entry {
            workflow: trimmed(&check["checkSuite"]["workflowRun"]["workflow"]["name"])
                .unwrap_or_default(),
            name,
            status,
            at: if status == "pending" {
                Some((i64::MAX, ""))
            } else {
                moment(check)
            },
            check: shown,
        };
        match kept
            .iter_mut()
            .find(|held| held.workflow == entry.workflow && held.name == entry.name)
        {
            Some(held) => {
                if entry.at >= held.at {
                    *held = entry;
                }
            }
            None => kept.push(entry),
        }
    }
    let shared: Vec<bool> = kept
        .iter()
        .map(|entry| kept.iter().filter(|other| other.name == entry.name).count() > 1)
        .collect();
    let mut shown: Vec<(bool, Value)> = kept
        .into_iter()
        .zip(shared)
        .map(|(entry, shared)| {
            let mut check = entry.check;
            if shared && !entry.workflow.is_empty() {
                check["name"] = json!(format!("{} / {}", entry.workflow, entry.name));
            }
            (matches!(entry.status, "failure" | "cancelled"), check)
        })
        .collect();
    shown.sort_by_key(|(failed, _)| !failed);
    shown.into_iter().map(|(_, check)| check).collect()
}

pub(crate) struct Run {
    pub(crate) id: u64,
    name: String,
    url: Option<String>,
    pull_requests: Vec<u64>,
}

fn workflow_run(raw: &Value) -> Option<Run> {
    let id = raw["id"].as_u64()?;
    Some(Run {
        id,
        name: trimmed(&raw["name"]).map_or_else(|| format!("Workflow run {id}"), str::to_owned),
        url: trimmed(&raw["html_url"]).map(str::to_owned),
        pull_requests: raw["pull_requests"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|pr| pr["number"].as_u64())
            .collect(),
    })
}

/// The run a check's link names.
fn run_of(check: &Value) -> Option<u64> {
    let url = check["url"].as_str()?;
    let rest = url.split_once("/actions/runs/")?.1;
    rest.split('/').next()?.parse().ok()
}

pub(crate) fn encoded(text: &str) -> String {
    let keep = |byte: u8| byte.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&byte);
    text.bytes()
        .map(|byte| match keep(byte) {
            true => char::from(byte).to_string(),
            false => format!("%{byte:02X}"),
        })
        .collect()
}

pub(crate) fn limited(error: &GitHubError) -> bool {
    matches!(
        error,
        GitHubError::RateLimit { .. } | GitHubError::Paused { .. }
    )
}

/// The runs a maintainer has to approve, or `None` when that cannot be told.
struct Workflows {
    waiting: Option<Vec<Run>>,
    unfinished: Vec<Run>,
}

pub(crate) struct Pull<'a> {
    pub repository: &'a Repository,
    pub number: u64,
    pub head_sha: &'a str,
    pub head_branch: &'a str,
    pub head_owner: Option<&'a str>,
    pub cross_repository: bool,
}

/// The actions the viewer's access allows, in the order upstream names them.
pub(crate) fn allowed_actions(
    writes: bool,
    deletes_head: bool,
    auto_merge: bool,
    can_update: bool,
    updates_branch: bool,
) -> Vec<&'static str> {
    let mut actions = Vec::new();
    if deletes_head {
        actions.push("delete-branch");
    }
    if writes {
        actions.push("merge");
        if auto_merge {
            actions.push("enable-auto-merge");
        }
        actions.extend(["disable-auto-merge", "revert", "approve-workflows"]);
    }
    if can_update {
        actions.extend(["ready", "draft", "close", "reopen"]);
    }
    if updates_branch {
        actions.push("update-branch");
    }
    actions
}

impl Listing {
    /// Upstream's `pullRequests.detail`, or its error.
    pub async fn detail(&self, input: &Value) -> Result<Value, Value> {
        let key = format!("detail {input}");
        if let Some(held) = self.held(&key, DETAIL_TTL_MS, MERGED_DETAIL_TTL_MS) {
            return Ok(held);
        }
        let repository = self.addressed(input).await?;
        let number = input["number"].as_u64().unwrap_or_default();
        let read = join(
            self.core(&repository, number),
            self.viewer(&repository.host),
        )
        .await;
        let (core, viewer) = read;
        let failed = |failure: ReadFailure| {
            let mut error = failure.wire();
            if error["_tag"] == "PullRequestOperationError" {
                error["operation"] = json!("detail");
            }
            error
        };
        let core = core.map_err(failed)?;
        let detail = self
            .shape(&repository, number, &core, viewer.ok())
            .await
            .map_err(failed)?;
        self.hold(key, detail.clone());
        Ok(detail)
    }

    /// The repository a reference made from a project names
    /// (`requireProject`).
    /// The host of the repository `input` names among the project's.
    pub(crate) async fn host_of(&self, input: &Value) -> Option<String> {
        let found = self.addressed(input).await.ok()?;
        Some(found.host)
    }

    pub(crate) async fn addressed(&self, input: &Value) -> Result<Repository, Value> {
        let of_project = json!({ "projectId": input["projectId"] });
        let (supported, unimplemented) = self.repositories(&of_project).await?;
        let wanted = talia_prims::js::trim(input["repository"].as_str().unwrap_or_default());
        let host = input["host"].as_str().map(str::to_lowercase);
        let own = supported.first();
        if let Some(own) = own
            && own.name.eq_ignore_ascii_case(wanted)
            && host.as_ref().is_none_or(|host| *host == own.host)
        {
            return Ok(own.clone());
        }
        let unsupported = json!({
            "_tag": "PullRequestUnavailableError",
            "reason": "provider-unsupported",
        });
        let (Some(own), None) = (own, unimplemented.first()) else {
            return Err(unsupported);
        };
        let Some(host) = host else {
            return Err(json!({
                "_tag": "PullRequestOperationError",
                "operation": "resolveRepository",
                "detail": "The change request does not belong to the selected project.",
            }));
        };
        let readable = host == own.host || crate::remote::is_github_name(&host);
        if readable && wanted.split('/').count() == 2 {
            return Ok(Repository {
                host,
                name: wanted.to_owned(),
                ..own.clone()
            });
        }
        Err(unsupported)
    }

    /// The pull request and what its repository allows, as GitHub has them.
    pub(crate) async fn core(
        &self,
        repository: &Repository,
        number: u64,
    ) -> Result<Value, ReadFailure> {
        let invalid = || ReadFailure {
            reason: Reason::Unsupported,
            detail: String::new(),
            operation: "detail",
        };
        let (owner, name) = repository.name.split_once('/').ok_or_else(invalid)?;
        // Enterprise hosts are asked with another document, which is not built.
        if repository.host != "github.com" {
            return Err(invalid());
        }
        let ask = |detailed: bool| {
            let request = GraphQlRequest {
                query: include_str!("github/queries/core.graphql")
                    .trim_end()
                    .to_owned(),
                operation_name: "PullRequestCore".to_owned(),
                variables: json!({
                    "owner": owner,
                    "name": name,
                    "number": number,
                    "headRef": format!("refs/pull/{number}/head"),
                    "required": true,
                    "requestedReviewers": 100,
                    "detailedChecks": detailed,
                    "mergeQueue": true,
                    "branchRules": true,
                }),
                max_bytes: None,
                timeout: None,
            };
            let context = Context::new(&repository.host, "getPullRequestDetail").interactive(true);
            async move { self.github.graphql(&context, request).await }
        };
        let mut answer = ask(true).await?;
        let on = |part: &str| {
            answer.problems.iter().any(|problem| {
                let path = problem.path.iter().flatten();
                path.into_iter().any(|step| step == part)
            })
        };
        // A credential that may not read the checks still reads the rest.
        if on("contexts") {
            answer = ask(false).await?;
        }
        // A head GitHub has no ref for cannot be compared with the base.
        let tolerated = !answer.problems.is_empty()
            && answer.problems.iter().all(|problem| {
                let path = problem.path.iter().flatten();
                path.into_iter().any(|step| step == "compare")
            });
        if !tolerated && let Some(error) = answer.error() {
            return Err(error.into());
        }
        let found = answer.data["repository"].clone();
        if found["pullRequest"].is_null() {
            // Upstream names no credential here, also for a repository it sees.
            return Err(GitHubError::NotFound {
                host: repository.host.clone(),
                operation: "getPullRequestDetail".to_owned(),
                errors: Vec::new(),
                credential: None,
                account: None,
                repository_visible: false,
            }
            .into());
        }
        Ok(found)
    }

    async fn runs(&self, host: &str, operation: &str, path: &str) -> Result<Value, GitHubError> {
        let context = Context::new(host, operation).interactive(true);
        let response = self.github.rest(&context, RestRequest::get(path)).await?;
        Ok(response.json().unwrap_or_default())
    }

    /// The runs waiting for approval. An answer is refused when the head is
    /// not this pull request's alone, since approving would start runs of
    /// another.
    pub(crate) async fn waiting(&self, pull: &Pull<'_>) -> Result<Option<Vec<Run>>, GitHubError> {
        let Some(head_owner) = pull.head_owner else {
            return Ok(None);
        };
        let host = pull.repository.host.as_str();
        let name = &pull.repository.name;
        let mut waiting = Vec::new();
        for page in 1.. {
            let path = format!(
                "repos/{name}/actions/runs?head_sha={}&branch={}&event=pull_request&status=action_required&per_page=100&page={page}",
                encoded(pull.head_sha),
                encoded(pull.head_branch),
            );
            let found = self
                .runs(host, "listWorkflowRunsRequiringApproval", &path)
                .await?;
            let runs = found["workflow_runs"].as_array();
            waiting.extend(
                runs.into_iter()
                    .flatten()
                    .filter(|run| {
                        (run["conclusion"] == "action_required"
                            || run["status"] == "action_required")
                            && run["head_branch"] == pull.head_branch
                    })
                    .filter_map(workflow_run),
            );
            if runs.is_none_or(|runs| runs.len() < 100) || waiting.len() > APPROVAL_LIMIT {
                break;
            }
        }
        let unnamed = waiting.iter().any(|run| run.pull_requests.is_empty());
        if waiting.len() > APPROVAL_LIMIT || (!pull.cross_repository && unnamed) {
            return Ok(None);
        }
        waiting.retain(|run| match run.pull_requests.is_empty() {
            true => pull.cross_repository,
            false => run.pull_requests.contains(&pull.number),
        });
        if waiting.is_empty() {
            return Ok(Some(waiting));
        }
        let Some((owner, repository)) = name.split_once('/') else {
            return Ok(None);
        };
        let mut after = Value::Null;
        let mut exact = Vec::new();
        let mut counted = 0;
        loop {
            let request = GraphQlRequest {
                query: include_str!("github/queries/heads.graphql")
                    .trim_end()
                    .to_owned(),
                operation_name: "PullRequestHeads".to_owned(),
                variables: match after.is_null() {
                    true => json!({ "owner": owner, "name": repository, "head": pull.head_branch }),
                    false => json!({
                        "owner": owner,
                        "name": repository,
                        "head": pull.head_branch,
                        "after": after,
                    }),
                },
                max_bytes: None,
                timeout: None,
            };
            let context = Context::new(host, "listWorkflowRunsRequiringApproval");
            let data = self.github.graphql(&context, request).await?.strict()?;
            let found = &data["repository"]["pullRequests"];
            for head in nodes(found) {
                counted += 1;
                let owner = head["headRepositoryOwner"]["login"].as_str();
                if head["headRefOid"] == pull.head_sha
                    && head["isCrossRepository"] == pull.cross_repository
                    && owner.is_some_and(|owner| owner.eq_ignore_ascii_case(head_owner))
                {
                    exact.push(head["number"].as_u64());
                }
            }
            if counted > APPROVAL_LIMIT {
                return Ok(None);
            }
            let next = found["pageInfo"]["endCursor"].clone();
            if found["pageInfo"]["hasNextPage"] != true || next == after || next.is_null() {
                break;
            }
            after = next;
        }
        Ok((exact == [Some(pull.number)]).then_some(waiting))
    }

    async fn workflows(&self, pull: &Pull<'_>) -> Result<Workflows, GitHubError> {
        let path = format!(
            "repos/{}/actions/runs?head_sha={}&per_page=100",
            pull.repository.name,
            encoded(pull.head_sha)
        );
        let unfinished = self.runs(&pull.repository.host, "listUnfinishedWorkflowRuns", &path);
        let (waiting, unfinished) = join(self.waiting(pull), unfinished).await;
        let waiting = match waiting {
            Err(error) if limited(&error) => return Err(error),
            found => found.unwrap_or_default(),
        };
        let unfinished = match unfinished {
            Err(error) if limited(&error) => return Err(error),
            found => found.unwrap_or_default(),
        };
        let unfinished = unfinished["workflow_runs"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|run| UNFINISHED.contains(&run["status"].as_str().unwrap_or_default()))
            .filter_map(workflow_run)
            .collect();
        Ok(Workflows {
            waiting,
            unfinished,
        })
    }

    async fn shape(
        &self,
        repository: &Repository,
        number: u64,
        found: &Value,
        viewer: Option<String>,
    ) -> Result<Value, ReadFailure> {
        let pr = &found["pullRequest"];
        let state = pr["state"].as_str().unwrap_or_default();
        let state = match state {
            _ if trimmed(&pr["mergedAt"]).is_some() || state == "MERGED" => "merged",
            "CLOSED" => "closed",
            _ => "open",
        };
        let rollup = &pr["commits"]["nodes"][0]["commit"]["statusCheckRollup"];
        let overall;
        let contexts: Vec<&Value> = match rollup.get("contexts") {
            Some(contexts) => nodes(contexts).collect(),
            None if rollup.is_null() => Vec::new(),
            None => {
                overall = json!({
                    "context": "Overall check status",
                    "state": rollup["state"],
                    "description": "Individual checks are unavailable with the current GitHub credential.",
                    "targetUrl": format!("{}/checks", pr["url"].as_str().unwrap_or_default()),
                });
                vec![&overall]
            }
        };
        let mut shown = checks(&contexts);

        let head_sha = trimmed(&pr["headRefOid"]);
        let head_owner = trimmed(&pr["headRepositoryOwner"]["login"]);
        let head_branch = pr["headRefName"].as_str().unwrap_or_default();
        let cross_repository = pr["isCrossRepository"] == true;
        let (waiting, unfinished) = match (state, head_sha) {
            ("open", Some(head_sha)) => {
                let pull = Pull {
                    repository,
                    number,
                    head_sha,
                    head_branch,
                    head_owner,
                    cross_repository,
                };
                let found = self.workflows(&pull).await?;
                (found.waiting, found.unfinished)
            }
            ("open", None) => (None, Vec::new()),
            _ => (Some(Vec::new()), Vec::new()),
        };
        let running: Vec<u64> = shown
            .iter()
            .filter(|check| check["status"] == "pending" || check["status"] == "action-required")
            .filter_map(run_of)
            .collect();
        for run in unfinished.iter().filter(|run| !running.contains(&run.id)) {
            shown.push(json!({
                "name": run.name,
                "status": "pending",
                "description": "This workflow run has not finished.",
                "url": run.url,
            }));
        }
        let represented: Vec<u64> = shown
            .iter()
            .filter(|check| check["status"] == "action-required")
            .filter_map(run_of)
            .collect();
        for run in waiting.iter().flatten() {
            if !represented.contains(&run.id) {
                shown.push(json!({
                    "name": run.name,
                    "status": "action-required",
                    "description": "A maintainer must approve this workflow before it can run.",
                    "url": run.url,
                }));
            }
        }
        if waiting.is_none() {
            shown.push(json!({
                "name": "Workflow approval status",
                "status": "action-required",
                "description": "GitHub could not determine whether workflows are awaiting approval.",
                "url": null,
                "placeholder": true,
            }));
        }

        let host = repository.host.as_str();
        let author = crate::github::actor(pr.get("author"), host);
        let mut reviewers = Vec::new();
        let mut teams = Vec::new();
        for request in nodes(&pr["reviewRequests"]) {
            let reviewer = &request["requestedReviewer"];
            if let Some(login) = trimmed(&reviewer["login"]) {
                reviewers.push(json!({ "login": login, "name": null, "avatarUrl": null }));
            } else if let Some(login) =
                trimmed(&reviewer["combinedSlug"]).or_else(|| trimmed(&reviewer["slug"]))
            {
                teams.push(json!({
                    "login": login,
                    "name": trimmed(&reviewer["teamName"]),
                    "avatarUrl": trimmed(&reviewer["teamAvatarUrl"]),
                }));
            }
        }
        reviewers.extend(teams);
        let labels: Vec<Value> = nodes(&pr["labels"])
            .filter_map(|label| {
                Some(json!({
                    "name": trimmed(&label["name"])?,
                    "color": trimmed(&label["color"]),
                    "description": trimmed(&label["description"]),
                }))
            })
            .collect();

        let base = &pr["baseRef"];
        let comparison = (pr["state"] == "OPEN" && base["compare"].is_object())
            .then(|| base["compare"]["behindBy"].as_u64());
        let behind = comparison.flatten();

        let method = |key: &str| found[key] == true;
        let mut merge = method("mergeCommitAllowed");
        let mut squash = method("squashMergeAllowed");
        let mut rebase = method("rebaseMergeAllowed");
        if base["refUpdateRule"]["requiresLinearHistory"] == true {
            merge = false;
        }
        for rule in nodes(&base["rules"]) {
            if rule["type"] == "REQUIRED_LINEAR_HISTORY" {
                merge = false;
            }
            let parameters = &rule["parameters"];
            if parameters["__typename"] != "PullRequestParameters" {
                continue;
            }
            if let Some(allowed) = parameters["allowedMergeMethods"].as_array() {
                let allows = |name: &str| allowed.iter().any(|method| method == name);
                merge &= allows("MERGE");
                squash &= allows("SQUASH");
                rebase &= allows("REBASE");
            }
        }

        let permission = &found["viewerPermission"];
        let writes = can_write(permission, &[]);
        let authored = pr["viewerDidAuthor"] == true;
        let updates_branch = comparison.is_some() && pr["viewerCanUpdateBranch"] == true;
        let merges_now = matches!(
            pr["mergeStateStatus"].as_str(),
            Some("CLEAN" | "HAS_HOOKS" | "UNSTABLE")
        );
        let has_head = !pr["headRef"].is_null();
        let head_permission = pr["headRepository"].get("viewerPermission");
        let actions = allowed_actions(
            writes,
            has_head && head_permission.is_some_and(|permission| can_write(permission, &[])),
            found["autoMergeAllowed"] == true && !merges_now,
            pr["viewerCanUpdate"] != false,
            updates_branch,
        );
        let mut permissions = Map::new();
        let mut allow = |key: &str, value: Value| permissions.insert(key.to_owned(), value);
        if writes {
            allow("stackRebase", json!(true));
        }
        allow("actions", json!(actions));
        allow("comment", json!(true));
        allow("resolve", json!(writes || authored));
        allow(
            "verdicts",
            match authored {
                // GitHub refuses an author's approval of their own change.
                true => json!(["comment"]),
                false => json!(["comment", "approve", "request-changes"]),
            },
        );
        let advisory = matches!(permission.as_str(), Some("READ" | "TRIAGE"));
        if advisory && !authored {
            allow("approvalAdvisory", json!(true));
        }
        allow("requestReviewers", json!(writes));
        if updates_branch {
            allow("updateMethods", json!(["merge", "rebase"]));
        }
        allow("labels", json!(can_write(permission, &["TRIAGE"])));
        allow(
            "maintainerEdits",
            json!(
                pr["state"] == "OPEN"
                    && cross_repository
                    && authored
                    && pr["headRepositoryOwner"]["__typename"] == "User"
                    && !pr["headRepository"].is_null()
                    && has_head
            ),
        );

        let merged_by = &pr["mergedBy"];
        let merged_by = trimmed(&merged_by["login"]).map(|login| {
            let mut actor = json!({
                "login": login,
                "name": trimmed(&merged_by["name"]),
                "avatarUrl": trimmed(&merged_by["avatarUrl"]),
            });
            if merged_by["__typename"] == "Bot" {
                actor["isBot"] = json!(true);
            }
            actor
        });
        let mergeability = match pr["mergeable"].as_str() {
            Some("MERGEABLE") => "mergeable",
            Some("CONFLICTING") => "conflicting",
            _ => "unknown",
        };

        let mut detail = Map::new();
        let mut put = |key: &str, value: Value| detail.insert(key.to_owned(), value);
        put("provider", json!("github"));
        put("capabilities", capabilities());
        put("projectId", json!(repository.project_id));
        put("projectTitle", json!(repository.title));
        put("workspaceRoot", json!(repository.root));
        put("repository", json!(repository.name));
        put("number", pr["number"].clone());
        put("title", pr["title"].clone());
        put("body", json!(pr["body"].as_str().unwrap_or_default()));
        put("url", pr["url"].clone());
        put("author", author);
        put("state", json!(state));
        put("isDraft", json!(pr["isDraft"] == true));
        put("mergeability", json!(mergeability));
        for key in ["additions", "deletions", "changedFiles"] {
            put(key, json!(pr[key].as_u64().unwrap_or(0)));
        }
        put("headBranch", json!(head_branch));
        put(
            "headRepositoryNameWithOwner",
            json!(trimmed(&pr["headRepository"]["nameWithOwner"])),
        );
        if let Some(sha) = head_sha {
            put("headSha", json!(sha));
        }
        put("baseBranch", pr["baseRefName"].clone());
        put("createdAt", pr["createdAt"].clone());
        put("updatedAt", pr["updatedAt"].clone());
        put("observedAt", json!(self.clock.now_millis()));
        put("mergedAt", json!(trimmed(&pr["mergedAt"])));
        if let Some(sha) = trimmed(&pr["mergeCommit"]["oid"]) {
            put("mergeCommitSha", json!(sha));
        }
        if let Some(by) = merged_by {
            put("mergedBy", by);
        }
        put("closedAt", json!(trimmed(&pr["closedAt"])));
        put("reviewers", json!(reviewers));
        put("labels", json!(labels));
        put("checks", json!(shown));
        put(
            "mergeCapabilities",
            json!({ "merge": merge, "squash": squash, "rebase": rebase }),
        );
        put("viewerPermissions", Value::Object(permissions));
        if let Some(viewer) = viewer.filter(|viewer| !viewer.trim().is_empty()) {
            put("viewer", json!(viewer));
        }
        put(
            "baseComparison",
            json!(match behind {
                None => "unknown",
                Some(0) => "up-to-date",
                Some(_) => "behind",
            }),
        );
        if let Some(behind) = behind {
            put("behindBy", json!(behind));
        }
        let queued = pr["isInMergeQueue"] == true;
        if pr.get("autoMergeRequest").is_some() {
            put(
                "autoMergeEnabled",
                json!(!pr["autoMergeRequest"].is_null() || queued),
            );
        }
        if let Some(method) = trimmed(&pr["autoMergeRequest"]["mergeMethod"]) {
            let method = method.to_lowercase();
            if ["merge", "squash", "rebase"].contains(&method.as_str()) {
                put("autoMergeMethod", json!(method));
            }
        }
        let entry = &pr["mergeQueueEntry"];
        if queued && entry.is_object() {
            let state = entry["state"].as_str().unwrap_or_default();
            put(
                "mergeQueue",
                json!({
                    "state": state.to_lowercase().replace('_', "-"),
                    "position": entry["position"],
                }),
            );
        }
        put(
            "maintainerCanModify",
            json!(pr["maintainerCanModify"] == true),
        );
        if let Some(waiting) = &waiting {
            put("workflowApprovalsRequired", json!(waiting.len()));
        }
        if let Some(removal) = nodes(&pr["mergeQueueRemovals"]).last()
            && removal.get("id").is_some()
        {
            put(
                "mergeQueueRemoval",
                json!({
                    "id": removal["id"],
                    "removedAt": removal["createdAt"],
                    "reason": trimmed(&removal["reason"]),
                }),
            );
        }
        let decision = rows::review_decision(&json!({ "reviewDecision": pr["reviewDecision"] }));
        put("reviewDecision", json!(decision));
        Ok(Value::Object(detail))
    }
}
