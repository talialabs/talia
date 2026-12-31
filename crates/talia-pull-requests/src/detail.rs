//! `pullRequests.detail` on GitHub (`PullRequestService.detail`,
//! `GitHubPullRequestApi.getPullRequestDetail`, `toPullRequestCore`).

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use futures_util::future::join;
use serde_json::{Map, Value, json};

use crate::activity::next_cursor;
use crate::answers::About;
use crate::bitbucket::waited_for;
use crate::github::{GitHubError, GraphQlRequest, Problem, RestRequest, carrying, rows};
use crate::list::{Listing, Repository, lock, partition};
use crate::summary::{ReadFailure, Reason};

const DETAIL_TTL_MS: i64 = 60_000;
const MERGED_DETAIL_TTL_MS: i64 = 10 * 60_000;
/// Runs a person could approve before the list of them is not to be trusted.
const APPROVAL_LIMIT: usize = 1_000;
const UNFINISHED: [&str; 5] = ["requested", "queued", "pending", "waiting", "in_progress"];
/// How long a refusal is not asked about again.
const REFUSED_MS: i64 = 10 * 60_000;
const REFUSALS: usize = 512;
/// Pages of 100 read of a head's checks.
/// How many pull requests are remembered to be shown at once
/// (`DETAIL_CACHE_CAPACITY`).
const SEEN_CAPACITY: usize = 128;
pub(crate) const CHECK_PAGES: usize = 10;
const UNREADABLE: &str = "GitHub returned an unreadable getPullRequestDetail response.";

/// What GitHub refused a login, so that it is not asked for twice every time.
#[derive(Default)]
pub(crate) struct Refusals(Mutex<HashMap<String, i64>>);

impl Refusals {
    fn known(&self, key: &str, now: i64) -> bool {
        let held = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        held.get(key).is_some_and(|at| now - at < REFUSED_MS)
    }

    fn remember(&self, key: &str, now: i64) {
        let mut held = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if held.len() >= REFUSALS {
            held.clear();
        }
        held.insert(key.to_owned(), now);
    }
}

/// The key of what is held about one pull request, however it was named.
pub(crate) fn ref_key(kind: &str, repository: &Repository, number: u64) -> String {
    format!(
        "{kind} {} {} {} {number} {}",
        repository.project_id,
        repository.host,
        repository.name.to_lowercase(),
        repository.login
    )
}

/// The head's checks, as far as they can be told.
pub(crate) struct Observed {
    pub state: &'static str,
    pub checks: Vec<Value>,
    /// Runs waiting for approval, or `None` when that cannot be told.
    pub approvals: Option<usize>,
}

fn state_of(pr: &Value) -> &'static str {
    let state = pr["state"].as_str().unwrap_or_default();
    match state {
        _ if trimmed(&pr["mergedAt"]).is_some() || state == "MERGED" => "merged",
        "CLOSED" => "closed",
        _ => "open",
    }
}

/// A GraphQL path as dotted words, indices as `#`.
fn path_of(problem: &Problem) -> String {
    let steps = problem.path.iter().flatten().map(|step| match step {
        Value::String(name) => name.as_str(),
        _ => "#",
    });
    steps.collect::<Vec<_>>().join(".")
}

/// GitHub can lack `refs/pull/<number>/head` for a pull request it answers.
pub(crate) fn missing_pull_ref(problem: &Problem) -> bool {
    problem.kind.as_deref() == Some("NOT_FOUND")
        && path_of(problem) == "repository.pullRequest.baseRef.compare"
}

/// A requested team the viewer cannot see.
fn refused_reviewer(problem: &Problem) -> bool {
    problem.kind.as_deref() == Some("FORBIDDEN")
        && path_of(problem) == "repository.pullRequest.reviewRequests.nodes.#.requestedReviewer"
}

/// A login that may not read the checks, only how they stand together.
fn refused_check(problem: &Problem) -> bool {
    const CONTEXTS: &str =
        "repository.pullRequest.commits.nodes.#.commit.statusCheckRollup.contexts";
    let path = path_of(problem);
    problem.kind.as_deref() == Some("FORBIDDEN")
        && [
            "Resource not accessible by personal access token",
            "Resource not accessible by integration",
        ]
        .contains(&problem.message.as_str())
        && (path == CONTEXTS || path.strip_prefix(CONTEXTS) == Some(".nodes.#"))
}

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

/// A time GitHub gives, which it leaves at year one for a run that has not had it.
fn real<'a>(raw: &'a Value, key: &str) -> Option<&'a str> {
    trimmed(&raw[key]).filter(|at| *at != "0001-01-01T00:00:00Z")
}

/// When a check last said something, to tell the newer of two apart.
fn moment(raw: &Value) -> Option<(i64, &str)> {
    let at = real(raw, "completedAt").or_else(|| real(raw, "startedAt"))?;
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
        for key in ["startedAt", "completedAt"] {
            if let Some(at) = real(check, key) {
                shown[key] = json!(at);
            }
        }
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
    pub interactive: bool,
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
    /// Upstream's `pullRequests.detail`, or its error. Without
    /// `allowStale: false` an earlier answer is given at once and a new one is
    /// read behind it.
    pub async fn detail(self: &Arc<Self>, input: &Value) -> Result<Value, Value> {
        let repository = self.named(input).await?;
        let number = input["number"].as_u64().unwrap_or_default();
        let key = ref_key("detail", &repository, number);
        let fresh = self.held(&key, DETAIL_TTL_MS, MERGED_DETAIL_TTL_MS);
        if fresh.is_none() && input["allowStale"] != false {
            let seen = lock(&self.seen).get(&key).map(|(_, seen)| seen.clone());
            if let Some(seen) = seen {
                self.read_behind(repository, input.clone(), key);
                return Ok(seen);
            }
        }
        let detail = match fresh {
            Some(held) => held,
            None => self.read_through(&repository, input, &key).await?,
        };
        self.notices.detail(input, &detail);
        Ok(detail)
    }

    /// The read behind an earlier answer, under the caller's credential. Its
    /// state is told as any read's is.
    fn read_behind(self: &Arc<Self>, repository: Repository, input: Value, key: String) {
        let this = Arc::clone(self);
        let read = async move {
            match this.read_through(&repository, &input, &key).await {
                Ok(detail) => this.notices.detail(&input, &detail),
                Err(error) => tracing::warn!(
                    %error,
                    "a pull request could not be read again behind the earlier answer"
                ),
            }
        };
        self.behind.spawn(carrying(read));
    }

    /// The project's repository on whichever forge `input` names.
    async fn named(&self, input: &Value) -> Result<Repository, Value> {
        if let Some((_, repository)) = self.on_gitlab(input).await {
            return Ok(repository);
        }
        if let Some((_, repository)) = self.on_forgejo(input).await {
            return Ok(repository);
        }
        if let Some((_, repository)) = self.on_bitbucket(input).await {
            return Ok(repository);
        }
        if let Some((_, repository)) = self.on_azure(input).await {
            return Ok(repository);
        }
        if let Some((_, repository)) = self.on_gitcafe(input).await {
            return Ok(repository);
        }
        if let Some((_, repository)) = self.on_tanstack(input).await {
            return Ok(repository);
        }
        if let Some((_, repository)) = self.on_origin(input).await {
            return Ok(repository);
        }
        self.addressed(input).await
    }

    /// The detail from the host, one read for all who ask at once, kept unless
    /// the pull request was forgotten meanwhile.
    async fn read_through(
        &self,
        repository: &Repository,
        input: &Value,
        key: &str,
    ) -> Result<Value, Value> {
        let number = input["number"].as_u64().unwrap_or_default();
        let about = About::of(repository, number);
        let mark = self.mark(&about);
        if let Some((glab, repository)) = self.on_gitlab(input).await {
            let detail = self.gitlab_detail(glab, &repository, input).await?;
            self.see(key, about, mark, &detail, || ());
            return Ok(detail);
        }
        if let Some((gt, repository)) = self.on_forgejo(input).await {
            let detail = self.forgejo_detail(gt, &repository, input).await?;
            self.see(key, about, mark, &detail, || ());
            return Ok(detail);
        }
        if let Some((api, repository)) = self.on_bitbucket(input).await {
            let detail = waited_for(self.bitbucket_detail(api, &repository, input)).await?;
            self.see(key, about, mark, &detail, || ());
            return Ok(detail);
        }
        if let Some((pages, repository)) = self.on_azure(input).await {
            let detail = self.azure_detail(pages, &repository, input).await?;
            self.see(key, about, mark, &detail, || ());
            return Ok(detail);
        }
        if let Some((api, repository)) = self.on_gitcafe(input).await {
            let detail = self.gitcafe_detail(api, &repository, input).await?;
            self.see(key, about, mark, &detail, || ());
            return Ok(detail);
        }
        if let Some((api, repository)) = self.on_tanstack(input).await {
            let detail = self.tanstack_detail(api, &repository, input).await?;
            self.see(key, about, mark, &detail, || ());
            return Ok(detail);
        }
        if let Some((pages, repository)) = self.on_origin(input).await {
            let detail = waited_for(self.origin_detail(pages, &repository, input)).await?;
            self.see(key, about, mark, &detail, || ());
            return Ok(detail);
        }
        let flight = self.flight(ref_key("core", repository, number));
        let _flight = flight.lock().await;
        if let Some(held) = self.held(key, DETAIL_TTL_MS, MERGED_DETAIL_TTL_MS) {
            return Ok(held);
        }
        let mark = self.mark(&about);
        let observed_at = self.clock.now_millis();
        let (core, viewer) =
            join(self.core(repository, number, true), self.viewer(repository)).await;
        let detail = match core {
            Ok(core) => {
                self.shape(repository, number, &core, viewer.ok(), observed_at)
                    .await
            }
            Err(failure) => Err(failure),
        };
        let detail = detail.map_err(|failure| {
            let mut error = failure.wire();
            if error["_tag"] == "PullRequestOperationError" {
                error["operation"] = json!("detail");
            }
            error
        })?;
        self.see(key, about.clone(), mark, &detail, || {
            self.hold_about(key.to_owned(), about, detail.clone());
            self.seed_checks(repository, number, &detail);
        });
        Ok(detail)
    }

    /// Notes what may be shown at once next time and does `also`, unless the
    /// pull request was forgotten since its read began. Whoever forgets waits
    /// here and clears both.
    fn see(&self, key: &str, about: About, mark: u64, detail: &Value, also: impl FnOnce()) {
        let mut seen = lock(&self.seen);
        if self.mark(&about) != mark {
            return;
        }
        seen.shift_remove(key);
        if seen.len() >= SEEN_CAPACITY {
            seen.shift_remove_index(0);
        }
        self.readings.note(about.clone(), detail);
        seen.insert(key.to_owned(), (about, detail.clone()));
        also();
    }

    /// The detail as the host has it now, for the watch: never an earlier
    /// answer, and from the background's share of the quota.
    pub async fn fresh_detail(&self, input: &Value) -> Result<Value, ReadFailure> {
        let detail = self.read_detail(input).await?;
        self.notices.detail(input, &detail);
        Ok(detail)
    }

    async fn read_detail(&self, input: &Value) -> Result<Value, ReadFailure> {
        let repository = self.named(input).await;
        let repository = repository.map_err(|error| ReadFailure::of_wire(&error))?;
        let number = input["number"].as_u64().unwrap_or_default();
        let key = ref_key("detail", &repository, number);
        let about = About::of(&repository, number);
        let mark = self.mark(&about);
        if let Some((glab, repository)) = self.on_gitlab(input).await {
            self.release(&key);
            let detail = self.gitlab_detail(glab, &repository, input).await;
            let detail = detail.map_err(|error| ReadFailure::of_wire(&error))?;
            self.see(&key, about, mark, &detail, || ());
            return Ok(detail);
        }
        if let Some((gt, repository)) = self.on_forgejo(input).await {
            self.release(&key);
            let detail = self.forgejo_detail(gt, &repository, input).await;
            let detail = detail.map_err(|error| ReadFailure::of_wire(&error))?;
            self.see(&key, about, mark, &detail, || ());
            return Ok(detail);
        }
        if let Some((api, repository)) = self.on_bitbucket(input).await {
            self.release(&key);
            let detail = self.bitbucket_detail(api, &repository, input).await;
            let detail = detail.map_err(|error| ReadFailure::of_wire(&error))?;
            self.see(&key, about, mark, &detail, || ());
            return Ok(detail);
        }
        if let Some((api, repository)) = self.on_tanstack(input).await {
            self.release(&key);
            let detail = self.tanstack_detail(api, &repository, input).await;
            let detail = detail.map_err(|error| ReadFailure::of_wire(&error))?;
            self.see(&key, about, mark, &detail, || ());
            return Ok(detail);
        }
        if let Some((pages, repository)) = self.on_azure(input).await {
            self.release(&key);
            let detail = self.azure_detail(pages, &repository, input).await;
            let detail = detail.map_err(|error| ReadFailure::of_wire(&error))?;
            self.see(&key, about, mark, &detail, || ());
            return Ok(detail);
        }
        if let Some((api, repository)) = self.on_gitcafe(input).await {
            self.release(&key);
            let detail = self.gitcafe_detail(api, &repository, input).await;
            let detail = detail.map_err(|error| ReadFailure::of_wire(&error))?;
            self.see(&key, about, mark, &detail, || ());
            return Ok(detail);
        }
        if let Some((pages, repository)) = self.on_origin(input).await {
            self.release(&key);
            let detail = self.origin_detail(pages, &repository, input).await;
            let detail = detail.map_err(|error| ReadFailure::of_wire(&error))?;
            self.see(&key, about, mark, &detail, || ());
            return Ok(detail);
        }
        let observed_at = self.clock.now_millis();
        let (core, viewer) = join(
            self.core(&repository, number, false),
            self.viewer(&repository),
        )
        .await;
        let core = core?;
        let viewer = viewer.ok();
        let mut detail = self
            .shape(&repository, number, &core, viewer, observed_at)
            .await?;
        let missing = match detail["state"] == "open" {
            true => self.missing_required(&repository, &core).await,
            false => Some(Vec::new()),
        };
        self.see(&key, about.clone(), mark, &detail, || {
            self.hold_about(key.clone(), about, detail.clone());
            self.seed_checks(&repository, number, &detail);
        });
        // For who waits for checks alone: what a page is shown does not have it.
        match missing {
            Some(missing) if missing.is_empty() => {}
            Some(missing) => detail["missingRequiredChecks"] = json!(missing),
            None => detail["requiredChecksUnread"] = json!(true),
        }
        Ok(detail)
    }

    /// The repository `input` names among the project's, without the login it
    /// is read with.
    pub(crate) async fn host_of(&self, input: &Value) -> Option<String> {
        let found = self.unread(input).await.ok()?;
        Some(found.host)
    }

    /// The repository to read for `input`, with the login it is read with.
    pub(crate) async fn addressed(&self, input: &Value) -> Result<Repository, Value> {
        let mut repository = self.unread(input).await?;
        repository.login = self.read_as(&repository).await;
        Ok(repository)
    }

    /// The repository a reference made from a project names
    /// (`requireProject`).
    pub(crate) async fn unread(&self, input: &Value) -> Result<Repository, Value> {
        let of_project = json!({ "projectId": input["projectId"] });
        let found = self.found(&of_project).await?;
        // The project as this machine knows it, on whatever forge it is, or with no
        // remote at all (upstream's `getShell`).
        let known = match found.first() {
            Some((_, repository)) => Some(repository.clone()),
            None => self.selected(&of_project).await,
        };
        let (supported, unimplemented) = partition(found);
        let wanted = talia_prims::js::trim(input["repository"].as_str().unwrap_or_default());
        let host = input["host"].as_str().map(str::to_lowercase);
        let own = supported.first();
        if let Some(own) = own
            && own.name.eq_ignore_ascii_case(wanted)
            && host.as_ref().is_none_or(|host| *host == own.host)
        {
            return Ok(own.clone());
        }
        // A GitLab change request is read through a checkout on its host, and
        // without one upstream says that a project is what is missing.
        if let Some(host) = &host
            && (host == "gitlab.com" || host.ends_with(".gitlab.com"))
            && own.is_none_or(|own| own.host != *host)
        {
            let (everywhere, _) = self.repositories(&json!({})).await?;
            if !everywhere.iter().any(|one| one.host == *host) {
                return Err(json!({
                    "_tag": "PullRequestUnavailableError",
                    "reason": "repository-without-project",
                    "host": host,
                }));
            }
        }
        let unsupported = json!({
            "_tag": "PullRequestUnavailableError",
            "reason": "provider-unsupported",
        });
        let Some(host) = host else {
            let (Some(_), None) = (own, unimplemented.first()) else {
                return Err(unsupported);
            };
            return Err(json!({
                "_tag": "PullRequestOperationError",
                "operation": "resolveRepository",
                "detail": "The change request does not belong to the selected project.",
            }));
        };
        // The project asked about may be of another machine, whose ids mean
        // nothing here (a shared pull request call), or another one than the
        // pull request's: a checkout on the named host does, one of that
        // repository first.
        let everywhere = self.repositories(&json!({ "host": host })).await?.0;
        let same = everywhere
            .iter()
            .find(|one| one.name.eq_ignore_ascii_case(wanted));
        if let Some(same) = same {
            return Ok(same.clone());
        }
        // Without one only github.com itself is read, and only for a project
        // known here: a token goes to no host nothing is checked out from.
        let lender = everywhere
            .iter()
            .find(|one| one.keyed.is_none())
            .or(known.as_ref().filter(|_| host == "github.com"));
        match lender.filter(|_| wanted.split('/').count() == 2) {
            Some(lender) => Ok(Repository {
                host,
                name: wanted.to_owned(),
                keyed: None,
                ..lender.clone()
            }),
            None => Err(unsupported),
        }
    }

    /// The pull request and what its repository allows, as GitHub has them:
    /// every check of its head, and the rules of the branch it merges into.
    /// `interactive` for a person who waits, so the quota's reserve is theirs.
    pub(crate) async fn core(
        &self,
        repository: &Repository,
        number: u64,
        interactive: bool,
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
        let ask = async |detailed: bool, reviewers: u32| {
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
                    "requestedReviewers": reviewers,
                    "detailedChecks": detailed,
                    "mergeQueue": true,
                    "branchRules": true,
                }),
                max_bytes: None,
                timeout: None,
            };
            let context = repository
                .context("getPullRequestDetail")
                .interactive(interactive);
            self.github.graphql(&context, request).await
        };
        let scope = self
            .github
            .credential_scope(&repository.host, &repository.name)
            .await;
        let refused_checks = format!("{scope} {} {}", repository.host, repository.name);
        let refused_reviewers = format!("{refused_checks} {number}");
        let now = || self.clock.now_millis();
        let read = async |detailed: bool| {
            if self.refused.known(&refused_reviewers, now()) {
                return ask(detailed, 0).await;
            }
            let answer = ask(detailed, 100).await?;
            let only_reviewers = answer.problems.iter().any(refused_reviewer)
                && answer
                    .problems
                    .iter()
                    .all(|problem| refused_reviewer(problem) || missing_pull_ref(problem));
            if !only_reviewers {
                return Ok(answer);
            }
            self.refused.remember(&refused_reviewers, now());
            ask(detailed, 0).await
        };
        let detailed = !self.refused.known(&refused_checks, now());
        let mut answer = read(detailed).await?;
        let unreadable_checks = detailed
            && answer.problems.iter().any(refused_check)
            && answer.problems.iter().all(|problem| {
                refused_check(problem) || refused_reviewer(problem) || missing_pull_ref(problem)
            });
        if unreadable_checks {
            self.refused.remember(&refused_checks, now());
            if answer.problems.iter().any(refused_reviewer) {
                self.refused.remember(&refused_reviewers, now());
            }
            answer = read(false).await?;
        }
        // A head GitHub has no ref for cannot be compared with the base.
        let tolerated = answer.problems.iter().all(missing_pull_ref);
        if !tolerated && let Some(error) = answer.error() {
            return Err(error.into());
        }
        let mut found = answer.data["repository"].clone();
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
        self.rest_of_checks(repository, number, &mut found, interactive)
            .await?;
        found["mergeRules"] = self.merge_rules(repository, &found, interactive).await?;
        Ok(found)
    }

    /// The checks past the first hundred, page by page. Each page names the
    /// head it read, so a push between two does not mix their checks.
    async fn rest_of_checks(
        &self,
        repository: &Repository,
        number: u64,
        found: &mut Value,
        interactive: bool,
    ) -> Result<(), ReadFailure> {
        let Some((owner, name)) = repository.name.split_once('/') else {
            return Ok(());
        };
        let head = found["pullRequest"]["headRefOid"].clone();
        let at = "/pullRequest/commits/nodes/0/commit/statusCheckRollup/contexts";
        let Some(contexts) = found.pointer(at) else {
            return Ok(());
        };
        let mut after = next_cursor(contexts);
        for _ in 1..CHECK_PAGES {
            let Some(cursor) = after.take() else {
                break;
            };
            let variables = json!({
                "owner": owner,
                "name": name,
                "number": number,
                "required": true,
                "after": cursor,
            });
            let data = self
                .detail_page(
                    repository,
                    "PullRequestCheckContexts",
                    include_str!("github/queries/check_contexts.graphql"),
                    variables,
                    interactive,
                )
                .await?;
            let pr = &data["repository"]["pullRequest"];
            if pr.is_null() || pr["headRefOid"] != head {
                return Err(ReadFailure {
                    reason: Reason::Failed,
                    detail: UNREADABLE.to_owned(),
                    operation: "detail",
                });
            }
            let page = &pr["commits"]["nodes"][0]["commit"]["statusCheckRollup"]["contexts"];
            let next = next_cursor(page);
            // A page that names itself as the next would be read for ever.
            if next.as_deref() == Some(&cursor) {
                break;
            }
            let more: Vec<Value> = nodes(page).cloned().collect();
            if let Some(held) = found
                .pointer_mut(at)
                .and_then(|contexts| contexts["nodes"].as_array_mut())
            {
                held.extend(more);
            }
            after = next;
        }
        Ok(())
    }

    /// Every rule of the branch a merge lands on, which for a stack is the one
    /// under all of it: `{refUpdateRule, rules: [..]}` and what the
    /// repository allows.
    pub(crate) async fn merge_rules(
        &self,
        repository: &Repository,
        found: &Value,
        interactive: bool,
    ) -> Result<Value, ReadFailure> {
        let Some((owner, name)) = repository.name.split_once('/') else {
            return Ok(Value::Null);
        };
        let pr = &found["pullRequest"];
        let base = pr["baseRefName"].as_str().unwrap_or_default();
        let branch = pr["stack"]["baseRefName"].as_str().unwrap_or(base);
        let page = async |after: Value| {
            let variables = json!({
                "owner": owner,
                "name": name,
                "ref": format!("refs/heads/{branch}"),
                "after": after,
            });
            let data = self
                .detail_page(
                    repository,
                    "PullRequestBaseMergeRules",
                    include_str!("github/queries/base_merge_rules.graphql"),
                    variables,
                    interactive,
                )
                .await?;
            Ok::<_, ReadFailure>(data["repository"].clone())
        };
        let (methods, mut branch_ref) = match branch == base {
            true => (found.clone(), pr["baseRef"].clone()),
            false => {
                let read = page(Value::Null).await?;
                let branch_ref = read["ref"].clone();
                (read, branch_ref)
            }
        };
        let linear = branch_ref["refUpdateRule"]["requiresLinearHistory"].clone();
        let mut rules: Vec<Value> = Vec::new();
        let mut seen = Vec::new();
        loop {
            let held = &branch_ref["rules"];
            rules.extend(nodes(held).cloned());
            if held["pageInfo"]["hasNextPage"] != true {
                break;
            }
            let next = held["pageInfo"]["endCursor"].clone();
            if next.is_null() || seen.contains(&next) {
                return Err(ReadFailure {
                    reason: Reason::Failed,
                    detail: UNREADABLE.to_owned(),
                    operation: "detail",
                });
            }
            seen.push(next.clone());
            branch_ref = page(next).await?["ref"].clone();
        }
        Ok(json!({
            "mergeCommitAllowed": methods["mergeCommitAllowed"],
            "squashMergeAllowed": methods["squashMergeAllowed"],
            "rebaseMergeAllowed": methods["rebaseMergeAllowed"],
            "requiresLinearHistory": linear,
            "rules": rules,
        }))
    }

    pub(crate) async fn detail_page(
        &self,
        repository: &Repository,
        operation_name: &str,
        document: &str,
        variables: Value,
        interactive: bool,
    ) -> Result<Value, ReadFailure> {
        let request = GraphQlRequest {
            query: document.to_owned(),
            operation_name: operation_name.to_owned(),
            variables,
            max_bytes: None,
            timeout: None,
        };
        let context = repository
            .context("getPullRequestDetail")
            .interactive(interactive);
        Ok(self.github.graphql(&context, request).await?.strict()?)
    }

    /// The runs waiting for approval. An answer is refused when the head is
    /// not this pull request's alone, since approving would start runs of
    /// another.
    pub(crate) async fn waiting(&self, pull: &Pull<'_>) -> Result<Option<Vec<Run>>, GitHubError> {
        let Some(head_owner) = pull.head_owner else {
            return Ok(None);
        };
        let name = &pull.repository.name;
        let mut waiting = Vec::new();
        for page in 1.. {
            let path = format!(
                "repos/{name}/actions/runs?head_sha={}&branch={}&event=pull_request&status=action_required&per_page=100&page={page}",
                encoded(pull.head_sha),
                encoded(pull.head_branch),
            );
            let context = pull
                .repository
                .context("listWorkflowRunsRequiringApproval")
                .interactive(pull.interactive);
            let response = self.github.rest(&context, RestRequest::get(path)).await?;
            let found = response.json().unwrap_or_default();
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
            let context = pull
                .repository
                .context("listWorkflowRunsRequiringApproval")
                .interactive(pull.interactive);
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
        let context = pull
            .repository
            .context("listUnfinishedWorkflowRuns")
            .interactive(pull.interactive);
        let unfinished = self.github.revalidated(&context, &path);
        let (waiting, unfinished) = join(self.waiting(pull), unfinished).await;
        let waiting = match waiting {
            Err(error) if limited(&error) => return Err(error),
            found => found.unwrap_or_default(),
        };
        let unfinished = match unfinished {
            Err(error) if limited(&error) => return Err(error),
            found => found.ok().flatten().unwrap_or_default(),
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

    /// The checks of the head, with the runs that have not reported one.
    pub(crate) async fn observed(
        &self,
        repository: &Repository,
        number: u64,
        found: &Value,
        interactive: bool,
    ) -> Result<Observed, ReadFailure> {
        let pr = &found["pullRequest"];
        let state = state_of(pr);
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
                    interactive,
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
        Ok(Observed {
            state,
            checks: shown,
            approvals: waiting.map(|runs| runs.len()),
        })
    }

    async fn shape(
        &self,
        repository: &Repository,
        number: u64,
        found: &Value,
        viewer: Option<String>,
        observed_at: i64,
    ) -> Result<Value, ReadFailure> {
        let pr = &found["pullRequest"];
        let observed = self.observed(repository, number, found, true).await?;
        let state = observed.state;
        let head_sha = trimmed(&pr["headRefOid"]);
        let head_branch = pr["headRefName"].as_str().unwrap_or_default();
        let cross_repository = pr["isCrossRepository"] == true;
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

        let landed = &found["mergeRules"];
        let method = |key: &str| landed[key] == true;
        let mut merge = method("mergeCommitAllowed");
        let mut squash = method("squashMergeAllowed");
        let mut rebase = method("rebaseMergeAllowed");
        if landed["requiresLinearHistory"] == true {
            merge = false;
        }
        for rule in landed["rules"].as_array().into_iter().flatten() {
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
        put("observedAt", json!(observed_at));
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
        put("checks", json!(observed.checks));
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
        if let Some(waiting) = observed.approvals {
            put("workflowApprovalsRequired", json!(waiting));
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
