//! What the code of a step, or of `onEnd`, reads and does on the project's
//! tracker and git host (`T3.issues.*`, `T3.pullRequests.*`), and the wait on a
//! pull request (`pullRequests.wait`). Upstream: `WorkflowForge.ts`,
//! `forgeApi.ts` and `fireWatches` of `WorkflowEngine.ts`.
//!
//! SECURITY: `issues.create`, `issues.comment`, `issues.setState`,
//! `pullRequests.comment` and `pullRequests.act` change things on a forge with
//! the server's own sign-ins. All five are in [`Forge::call`], reached only by
//! the host's `forge` request, which a definition file makes from a step.

use std::collections::HashMap;

use serde_json::{Map, Value, json};
use talia_fold::change_request_key;
use talia_kernel::{MISSING_CHECK_MS, WATCHED_DETAIL};

use crate::engine::Engine;
use crate::host::Answer;
use crate::opened::{Forge, page};
use crate::references::{self, Reference};
use crate::store;

/// The host is asked about a waited-on pull request this often.
const LOOK_EVERY_MS: i64 = 60_000;
/// Checks take a moment to be listed after a push, so "none" only counts once
/// it has stayed none.
const NO_CHECKS_AFTER_MS: i64 = 2 * 60_000;

/// What a listing takes besides its project, as `issues.list` and
/// `pullRequests.list` name it; the tracker or host decodes each.
const ISSUE_QUERY: [&str; 6] = ["state", "labels", "query", "assignee", "sort", "limit"];
const PULL_REQUEST_QUERY: [&str; 3] = ["state", "query", "limit"];
const ISSUE_FIELDS: [&str; 5] = ["projectId", "tracker", "host", "scope", "key"];
const PULL_REQUEST_FIELDS: [&str; 4] = ["projectId", "host", "repository", "number"];

/// Why a call did nothing: what `T3` says of it, and what the tracker or the
/// host said, which a step's text ends with (`WorkflowForgeError`).
#[derive(Debug, PartialEq)]
pub(crate) struct Refused {
    pub(crate) problem: String,
    pub(crate) cause: Option<Value>,
}

impl From<String> for Refused {
    fn from(problem: String) -> Self {
        Self {
            problem,
            cause: None,
        }
    }
}

impl Refused {
    fn by(problem: &str, error: Value) -> Self {
        Self {
            problem: problem.to_owned(),
            cause: Some(said(error)),
        }
    }
}

/// `text` of `workflow.ts`.
impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.problem)?;
        let cause = self.cause.as_ref();
        match cause.and_then(|cause| cause.as_str().or_else(|| cause["message"].as_str())) {
            Some(cause) => write!(f, ": {cause}"),
            None => Ok(()),
        }
    }
}

/// The service's error with the `message` upstream's class of its `_tag` writes.
/// A listing's own entry has one already.
fn said(mut error: Value) -> Value {
    if !error.is_object() || error["message"].is_string() {
        return error;
    }
    let text = |key: &str| error[key].as_str();
    let operation = || {
        let operation = text("operation").unwrap_or_default();
        let detail = text("detail").unwrap_or_default();
        format!("operation {operation} failed: {detail}")
    };
    let message = match text("_tag") {
        Some("IssueOperationError") => format!("Issue {}", operation()),
        Some("PullRequestOperationError") => format!("Pull request {}", operation()),
        Some("IssueTrackerConnectionError") => format!(
            "{} connection failed: {}",
            text("tracker").unwrap_or_default(),
            text("detail").unwrap_or_default()
        ),
        Some("IssueUnavailableError") => match text("reason") {
            Some("tool-missing") => {
                "The tool this tracker is read through is not installed or set up."
            }
            Some("unauthenticated") => "This tracker has no working credentials.",
            _ => "Issues cannot be browsed for this project yet.",
        }
        .to_owned(),
        Some("PullRequestUnavailableError") => match text("reason") {
            Some("cli-missing") => text("requirement")
                .unwrap_or("The tool this host is read through is not installed or set up.")
                .to_owned(),
            Some("cli-unauthenticated") => text("requirement")
                .unwrap_or("This host has no working credentials.")
                .to_owned(),
            Some("repository-without-project") => match text("host") {
                Some(host) => format!(
                    "No project in T3 Code is on {host}. Add any {host} project to read its change requests."
                ),
                None => format!(
                    "{} is not a project in T3 Code. Add it as a project to read its change requests.",
                    text("repository").unwrap_or("This repository")
                ),
            },
            _ => "Change requests cannot be browsed for this project's host yet.".to_owned(),
        },
        _ => return error,
    };
    error["message"] = message.into();
    error
}

fn fields_of(from: &Value, names: &[&str]) -> Map<String, Value> {
    names
        .iter()
        .filter_map(|name| Some(((*name).to_owned(), from.get(*name)?.clone())))
        .collect()
}

fn with(mut map: Map<String, Value>, name: &str, value: Value) -> Value {
    if !value.is_null() {
        map.insert(name.to_owned(), value);
    }
    Value::Object(map)
}

impl Forge {
    async fn issue(&self, method: &str, input: Value, reason: &str) -> Result<Value, Refused> {
        let done = self.issues.issues(method, input).await;
        done.map_err(|error| {
            tracing::warn!(%error, "{reason}");
            Refused::by(reason, error)
        })
    }

    async fn pull_request(
        &self,
        method: &str,
        input: Value,
        reason: &str,
    ) -> Result<Value, Refused> {
        let done = self.pull_requests.pull_requests(method, input).await;
        done.map_err(|error| {
            tracing::warn!(%error, "{reason}");
            Refused::by(reason, error)
        })
    }

    /// An issue by its web address, or as a trigger or a listing gave it.
    async fn issue_ref(&self, address: &Value) -> Result<Map<String, Value>, Refused> {
        let Some(project) = address["project"].as_str() else {
            return Ok(fields_of(address, &ISSUE_FIELDS));
        };
        let url = address["url"].as_str().unwrap_or_default();
        let input = json!({ "url": url, "preferredProjectId": self.project_id(project).await? });
        let reason = format!("Could not find the issue at {url}");
        let found = self.issue("resolveUrl", input, &reason).await?;
        Ok(fields_of(&found, &ISSUE_FIELDS))
    }

    async fn pull_request_ref(&self, address: &Value) -> Result<Map<String, Value>, Refused> {
        let Some(project) = address["project"].as_str() else {
            return Ok(fields_of(address, &PULL_REQUEST_FIELDS));
        };
        let url = address["url"].as_str().unwrap_or_default();
        let key = change_request_key(url)
            .ok_or_else(|| format!("{url} is not a pull request address."))?;
        let mut found = Map::new();
        found.insert("projectId".into(), self.project_id(project).await?.into());
        found.insert("host".into(), key.host.into());
        found.insert("repository".into(), key.repository.into());
        found.insert("number".into(), key.number.into());
        Ok(found)
    }

    /// A pull request as it now is, and as a run touches it. `method` is
    /// `detail`, or [`WATCHED_DETAIL`] to learn which required checks are missing.
    /// Fresh, not a held copy: checks that passed before a push must not end a
    /// wait after it.
    async fn look_at(
        &self,
        method: &str,
        address: &Value,
    ) -> Result<(Value, Option<Reference>), Refused> {
        let input = self.pull_request_ref(address).await?;
        let named = Value::Object(input.clone());
        let input = with(input, "allowStale", false.into());
        let reason = "Could not read the pull request";
        let detail = self.pull_request(method, input, reason).await?;
        let seen = references::pull_request(
            &named,
            detail["title"].as_str().unwrap_or_default(),
            detail["url"].as_str(),
            detail["state"].as_str(),
        );
        Ok((detail, seen))
    }

    /// The listing's entries, open ones when no `state` is asked for.
    async fn listing(&self, query: &Value, names: &[&str]) -> Result<Value, String> {
        let project = query["project"].as_str().unwrap_or_default();
        let mut input = fields_of(query, names);
        input.insert("projectId".into(), self.project_id(project).await?.into());
        input.entry("state").or_insert_with(|| "open".into());
        Ok(Value::Object(input))
    }

    /// One call of `T3.issues` or `T3.pullRequests`. `args` are the call's own.
    /// `touched` is set to what the step then has touched.
    pub(crate) async fn call(
        &self,
        call: &str,
        args: &Value,
        touched: &mut Option<Reference>,
    ) -> Result<Value, Refused> {
        let address = &args["address"];
        // An address that is a whole listing row says what the item is called.
        let title = address["title"].as_str().unwrap_or_default();
        let url = address["url"].as_str();
        match call {
            "issues.list" => {
                let input = self.listing(&args["query"], &ISSUE_QUERY).await?;
                let reason = "Could not list issues";
                let listed = self.issue("list", input, reason).await?;
                let listed = page(listed).map_err(|problem| Refused::by(reason, problem))?;
                Ok(Value::Array(listed.entries))
            }
            "issues.read" => {
                let input = Value::Object(self.issue_ref(address).await?);
                let named = input.clone();
                let detail = self
                    .issue("detail", input, "Could not read the issue")
                    .await?;
                *touched = references::issue(
                    &named,
                    detail["title"].as_str().unwrap_or_default(),
                    detail["url"].as_str(),
                    detail["state"]["category"].as_str(),
                );
                Ok(detail)
            }
            "issues.comment" => {
                let input = self.issue_ref(address).await?;
                let input = with(input, "body", args["body"].clone());
                let named = input.clone();
                self.issue("comment", input, "Could not comment on the issue")
                    .await?;
                *touched = references::issue(&named, title, url, None);
                Ok(Value::Null)
            }
            "issues.setState" => {
                let input = self.issue_ref(address).await?;
                let input = with(input, "state", args["state"].clone());
                let reason = "Could not change the issue's state";
                let named = input.clone();
                self.issue("setState", input, reason).await?;
                *touched = references::issue(&named, title, url, None);
                Ok(Value::Null)
            }
            "issues.create" => {
                let new = &args["input"];
                let project = new["project"].as_str().unwrap_or_default();
                let project = json!({ "projectId": self.project_id(project).await? });
                let reason = "Could not find the project's issue tracker";
                let scope = self.issue("projectScope", project, reason).await?;
                let mut input = fields_of(&scope, &["projectId", "tracker", "host", "scope"]);
                input.extend(fields_of(new, &["title"]));
                let given = |name: &str, or: Value| new.get(name).cloned().unwrap_or(or);
                input.insert("body".into(), given("body", "".into()));
                input.insert("labels".into(), given("labels", json!([])));
                input.insert("assignees".into(), given("assignees", json!([])));
                let mut named = scope.clone();
                let title = new["title"].as_str().unwrap_or_default();
                let created = self
                    .issue("create", Value::Object(input), "Could not file the issue")
                    .await?;
                named["key"] = created["key"].clone();
                let url = created["url"].as_str();
                *touched = references::issue(&named, title, url, Some("open"));
                Ok(created)
            }
            "pullRequests.list" => {
                let input = self.listing(&args["query"], &PULL_REQUEST_QUERY).await?;
                let reason = "Could not list pull requests";
                let listed = self.pull_request("list", input, reason).await?;
                let listed = page(listed).map_err(|problem| Refused::by(reason, problem))?;
                Ok(Value::Array(listed.entries))
            }
            "pullRequests.read" => {
                let (detail, seen) = self.look_at("detail", address).await?;
                *touched = seen;
                Ok(detail)
            }
            "pullRequests.comment" => {
                let input = self.pull_request_ref(address).await?;
                let input = with(input, "body", args["body"].clone());
                let reason = "Could not comment on the pull request";
                let named = input.clone();
                self.pull_request("comment", input, reason).await?;
                *touched = references::pull_request(&named, title, url, None);
                Ok(Value::Null)
            }
            "pullRequests.act" => {
                let input = self.pull_request_ref(address).await?;
                let action = args["action"].as_str().unwrap_or_default();
                let reason = format!("Could not {action} the pull request");
                let Value::Object(input) = with(input, "action", action.into()) else {
                    return Err(reason.into());
                };
                let input = with(input, "mergeMethod", args["mergeMethod"].clone());
                let named = input.clone();
                self.pull_request("runAction", input, &reason).await?;
                *touched = references::pull_request(&named, title, url, None);
                Ok(Value::Null)
            }
            other => Err(format!("There is no call {other}.").into()),
        }
    }
}

/// What a wait on a pull request keeps for the engine to look at.
struct Watched {
    until: String,
    pull_request: Value,
}

impl Watched {
    /// `None` for what is not such a wait: an agent's turn is watched too.
    fn of(json: &str) -> Option<Self> {
        let mut watch: Value = serde_json::from_str(json).ok()?;
        if watch["kind"] != "pullRequest" {
            return None;
        }
        Some(Self {
            until: watch["until"].as_str()?.to_owned(),
            pull_request: watch["pullRequest"].take(),
        })
    }
}

/// Whether the base branch requires a check that the head does not list, or may
/// do so: which ones it requires could not be read. GitHub lists one only once
/// its job exists.
fn lacks_required(detail: &Value) -> bool {
    detail["requiredChecksUnread"] == true
        || detail["missingRequiredChecks"]
            .as_array()
            .is_some_and(|names| !names.is_empty())
}

/// Whether any listed check still runs, one that is not required too: a missing
/// one may start after it.
fn runs_any(detail: &Value) -> bool {
    let checks = detail["checks"].as_array().into_iter().flatten();
    checks
        .filter(|check| check["placeholder"] != true)
        .any(|check| check["status"] == "pending")
}

/// Where a pull request stands (`standingOf`). Required checks decide when the
/// host marks any as required; otherwise all of them do. Unlike upstream, a
/// required one that is missing counts as pending, unless another required one
/// has failed: a failed optional one says nothing of it.
fn standing_of(detail: &Value) -> Value {
    let listed: Vec<&Value> = detail["checks"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|check| check["placeholder"] != true)
        .collect();
    let lacks_required = lacks_required(detail);
    let required = lacks_required || listed.iter().any(|check| check["required"] == true);
    let counted: Vec<&&Value> = listed
        .iter()
        .filter(|check| !required || check["required"] == true)
        .collect();
    let any = |statuses: &[&str]| {
        counted.iter().any(|check| {
            check["status"]
                .as_str()
                .is_some_and(|status| statuses.contains(&status))
        })
    };
    // Nothing moves an `action-required` check but a person, so a run waiting
    // for it would wait for good. Pending first: the wait is for none of them
    // still running, even once one has failed.
    let checks = if counted.is_empty() && !lacks_required {
        "none"
    } else if any(&["pending"]) {
        "pending"
    } else if any(&["failure", "cancelled", "action-required"]) {
        "failing"
    } else if lacks_required {
        "pending"
    } else {
        "passing"
    };
    json!({
        "state": detail["state"],
        "checks": checks,
        "mergeability": detail["mergeability"],
        "url": detail["url"],
    })
}

/// Whether a wait `until` this is over, the host having listed no checks for
/// `without_checks_ms`.
fn is_settled(until: &str, standing: &Value, without_checks_ms: i64) -> bool {
    if standing["state"] != "open" {
        return true;
    }
    if until != "checks" {
        return false;
    }
    match standing["checks"].as_str() {
        Some("none") => without_checks_ms >= NO_CHECKS_AFTER_MS,
        checks => checks != Some("pending"),
    }
}

impl Engine {
    /// Keeps against `step` what it touched. It is only for a person to read:
    /// a step never fails over it.
    pub(crate) async fn touched(&self, run_id: &str, step: &str, reference: Option<Reference>) {
        let Some(reference) = reference else {
            return;
        };
        let step = step.to_owned();
        let kept = self
            .write(run_id, move |run| run.note(Some(&step), &reference))
            .await;
        if let Err(error) = kept {
            tracing::warn!(run = run_id, %error, "what a step touched was not kept");
        }
    }

    /// The host's `forge` request. A refusal is the step's to catch, so it is
    /// an answer and not an error.
    pub(crate) async fn forge_call(&self, run_id: &str, fields: &mut Map<String, Value>) -> Answer {
        let step = fields.remove("step").unwrap_or(Value::Null);
        let call = fields.remove("name").unwrap_or(Value::Null);
        let args = fields.remove("args").unwrap_or(Value::Null);
        let call = call.as_str().unwrap_or_default();
        let Some(forge) = &self.forge else {
            let what = if call.starts_with("issues.") {
                "Issues"
            } else {
                "Pull requests"
            };
            let problem = format!("{what} are not available to workflows on this server.");
            return Ok(json!({ "problem": problem }));
        };
        let mut touched = None;
        let done = forge.call(call, &args, &mut touched).await;
        self.touched(run_id, step.as_str().unwrap_or_default(), touched)
            .await;
        Ok(match done {
            Ok(value) => json!({ "value": value }),
            Err(Refused { problem, cause }) => {
                let mut answer = json!({ "problem": problem });
                if let Some(cause) = cause {
                    answer["cause"] = cause;
                }
                answer
            }
        })
    }

    /// Ends each wait on a pull request that has got where the wait wanted it
    /// (`fireWatches`). The wait's own timeout ends one that cannot be read.
    pub(crate) async fn fire_watches(&self) -> talia_store::Result<()> {
        let Some(forge) = &self.forge else {
            return Ok(());
        };
        // Waits on the same pull request share one read of the host.
        let mut read: HashMap<String, (Value, Option<Reference>)> = HashMap::new();
        for (run_id, name) in self.store.read(store::watched).await? {
            let (run, step) = (run_id.clone(), name.clone());
            let wait = self
                .store
                .read(move |conn| store::wait(conn, &run, &step))
                .await?;
            let Some(watch) = wait.and_then(|wait| Watched::of(wait.watch_json.as_deref()?)) else {
                continue;
            };
            let id = format!("{run_id}/{name}");
            let now = self.env.clock.now_millis();
            {
                let mut looks = self.looks.lock().await;
                if looks
                    .watched
                    .get(&id)
                    // Not in a time to come: the clock may have been set back.
                    .is_some_and(|last| (0..LOOK_EVERY_MS).contains(&(now - last)))
                {
                    continue;
                }
                looks.watched.insert(id.clone(), now);
            }
            let method = match watch.until.as_str() {
                "checks" => WATCHED_DETAIL,
                _ => "detail",
            };
            let asked = format!("{method} {}", watch.pull_request);
            let (detail, seen) = match read.get(&asked) {
                Some(looked) => looked.clone(),
                None => match forge.look_at(method, &watch.pull_request).await {
                    Ok(looked) => {
                        read.insert(asked, looked.clone());
                        looked
                    }
                    Err(error) => {
                        tracing::warn!(
                            wait = id,
                            %error,
                            "a workflow could not look at a pull request"
                        );
                        continue;
                    }
                },
            };
            // Each look keeps where the pull request stands on the wait's step.
            self.touched(&run_id, &name, seen).await;
            let standing = standing_of(&detail);
            // How long the host has listed no checks, not how long the wait is
            // open: a push can clear the list for a moment in a long wait.
            let without = {
                let mut looks = self.looks.lock().await;
                if standing["checks"] == "none" {
                    now - *looks.no_checks_since.entry(id.clone()).or_insert(now)
                } else {
                    looks.no_checks_since.remove(&id);
                    0
                }
            };
            let overdue = watch.until == "checks" && self.is_overdue(&id, &detail, now).await;
            if !overdue && !is_settled(&watch.until, &standing, without) {
                continue;
            }
            if overdue && standing["checks"] == "pending" {
                let missing = &detail["missingRequiredChecks"];
                tracing::warn!(wait = id, %missing, "a required check never came, or which ones are required stayed unread");
            }
            let woke = json!({ "expired": false, "value": standing });
            self.write(&run_id, move |run| run.wait_claimed(&name, &woke))
                .await?;
            let mut looks = self.looks.lock().await;
            looks.watched.remove(&id);
            looks.no_checks_since.remove(&id);
            looks.missing_since.remove(&id);
        }
        Ok(())
    }

    /// Whether a required check of this commit has stayed missing for too long
    /// with nothing else running: one that never comes (renamed, or its workflow
    /// skipped) must not hold the wait for good.
    async fn is_overdue(&self, id: &str, detail: &Value, now: i64) -> bool {
        let mut looks = self.looks.lock().await;
        if !lacks_required(detail) || runs_any(detail) {
            looks.missing_since.remove(id);
            return false;
        }
        let head = &detail["headSha"];
        let since = looks
            .missing_since
            .entry(id.to_owned())
            .or_insert_with(|| (now, head.clone()));
        if since.1 != *head || since.0 > now {
            *since = (now, head.clone());
        }
        now - since.0 >= MISSING_CHECK_MS
    }
}

#[cfg(test)]
mod standing {
    use super::{Value, is_settled, standing_of};

    #[test]
    fn says_what_upstream_says() {
        let recorded = include_str!("../tests/fixtures/standing.json");
        let cases: Vec<Value> = serde_json::from_str(recorded).unwrap();
        for case in cases {
            let standing = standing_of(&case["detail"]);
            assert_eq!(standing, case["standing"], "{}", case["detail"]);
            for one in case["settled"].as_array().unwrap() {
                let until = one["until"].as_str().unwrap();
                let without = one["without"].as_i64().unwrap();
                let settled = is_settled(until, &standing, without);
                assert_eq!(settled, one["is"].as_bool().unwrap(), "{one} {standing}");
            }
        }
    }
}
