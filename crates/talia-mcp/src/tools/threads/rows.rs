//! What an agent reads about a thread: the row of a list and the head of a
//! read (`listItemFromShell`, `threadDetail` in `OrchestratorMcpService.ts`).

use serde_json::{Map, Value, json};
use talia_contracts::DateTimeUtc;
use talia_model::ThreadRecords;
use talia_prims::js;

use super::access::text;
use super::links::thread_link_for;
use crate::caller::Caller;

/// Open pull requests shown of each thread.
const PULL_REQUEST_PREVIEW: usize = 5;
/// Providers report whole shell commands as descriptions.
const DESCRIPTION_MAX: usize = 500;

/// What both forms need to know about the call.
pub(crate) struct View<'a> {
    pub caller: &'a Caller,
    pub environment_id: &'a str,
    pub now: i64,
}

/// Fields put together in order. One without a value is left out.
#[derive(Default)]
pub(crate) struct Fields(Map<String, Value>);

impl Fields {
    pub fn set(&mut self, key: &str, value: impl Into<Value>) -> &mut Self {
        self.0.insert(key.to_owned(), value.into());
        self
    }

    pub fn maybe(&mut self, key: &str, value: Option<impl Into<Value>>) -> &mut Self {
        if let Some(value) = value {
            self.set(key, value);
        }
        self
    }

    /// A field of a stored record, `null` when it has none.
    pub fn copy(&mut self, from: &Value, key: &str) -> &mut Self {
        let value = from.get(key).cloned().unwrap_or_default();
        self.set(key, value)
    }

    pub fn into_value(self) -> Value {
        Value::Object(self.0)
    }
}

fn present<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    value.get(key).filter(|value| !value.is_null())
}

fn millis(value: &Value, key: &str) -> Option<i64> {
    let time = DateTimeUtc::parse(text(value, key)?).ok()?;
    Some(time.epoch_millis())
}

fn list<'a>(value: &'a Value, key: &str) -> &'a [Value] {
    value
        .get(key)
        .and_then(Value::as_array)
        .map_or(&[], Vec::as_slice)
}

/// Work the agent waits for keeps a thread live after its turn (`threadStatus`).
pub(crate) fn status(shell: &Value) -> &str {
    if let Some(activity) = text(shell, "activityRunStatus") {
        return activity;
    }
    let status = text(shell, "status").unwrap_or_default();
    let holds = list(shell, "pendingBackgroundTasks").iter().any(|task| {
        matches!(text(task, "kind"), Some("subagent" | "background_task"))
            || task.get("awaited") == Some(&Value::Bool(true))
    });
    if status != "failed" && holds {
        "waiting"
    } else {
        status
    }
}

/// `isSnoozed`: what the sidebar shows as snoozed.
pub(crate) fn is_snoozed(shell: &Value, now: i64) -> bool {
    if millis(shell, "snoozedUntil").is_none_or(|until| until <= now) {
        return false;
    }
    let guests = shell.get("pendingGuestMessageCount");
    if guests.and_then(Value::as_i64).unwrap_or(0) > 0 {
        return false;
    }
    let snoozed_at = millis(shell, "snoozedAt");
    if let Some(request) = present(shell, "pendingRuntimeRequest")
        && (text(request, "kind") != Some("user_input")
            || snoozed_at.is_none_or(|at| millis(request, "createdAt").is_some_and(|it| it > at)))
    {
        return false;
    }
    let completed = millis(shell, "latestRunCompletedAt");
    let woke_on_error = text(shell, "status") == Some("failed")
        && snoozed_at.is_none_or(|at| completed.is_some_and(|it| it > at));
    !woke_on_error
}

fn settlement(fields: &mut Fields, thread: &Value) {
    let settled = text(thread, "settledOverride") == Some("settled");
    let at = text(thread, "settledAt").filter(|_| settled);
    fields.set("settled", settled).set("settledAt", at);
}

fn snooze(fields: &mut Fields, shell: &Value, now: i64) {
    let snoozed = is_snoozed(shell, now);
    let until = text(shell, "snoozedUntil").filter(|_| snoozed);
    fields.set("snoozed", snoozed).set("snoozedUntil", until);
}

fn description(text: &str) -> String {
    if js::utf16_len(text) <= DESCRIPTION_MAX {
        return text.to_owned();
    }
    let cut = talia_timeline::grapheme_prefix(text, DESCRIPTION_MAX - 3);
    format!("{}...", js::trim_end(&cut))
}

/// Without the provider's own links between tasks.
fn background_tasks(shell: &Value) -> Vec<Value> {
    let task = |task: &Value| {
        let mut fields = Fields::default();
        fields
            .copy(task, "taskId")
            .maybe("runId", task.get("runId").cloned())
            .copy(task, "kind")
            .maybe("description", text(task, "description").map(description))
            .maybe("awaited", task.get("awaited").cloned());
        if text(task, "kind") == Some("subagent") {
            fields.maybe("childThreadId", task.get("childThreadId").cloned());
        }
        fields.into_value()
    };
    list(shell, "pendingBackgroundTasks")
        .iter()
        .map(task)
        .collect()
}

/// `isProviderNativeSubagentThread`: nobody can send it a message.
fn is_read_only(thread: &Value) -> bool {
    thread["lineage"]["relationshipToParent"] == "subagent"
        && thread["creationSource"] == "provider"
}

struct PullRequests {
    links: Vec<Value>,
    visible: usize,
    open: usize,
}

/// Watched ones first, then by their last change (`threadPullRequests`).
fn pull_requests(links: &[Value]) -> PullRequests {
    let state = |link: &Value| text(&link["snapshot"], "state").map(str::to_owned);
    let visible: Vec<&Value> = links
        .iter()
        .filter(|link| text(link, "source") != Some("stack-dismissed"))
        .collect();
    let mut open: Vec<&Value> = visible
        .iter()
        .copied()
        .filter(|link| !matches!(state(link).as_deref(), Some("merged" | "closed")))
        .collect();
    let changed = |link: &Value| {
        millis(&link["snapshot"], "updatedAt")
            .or_else(|| millis(link, "linkedAt"))
            .unwrap_or(0)
    };
    open.sort_by_key(|link| {
        let watched = link.get("watch").is_some();
        (std::cmp::Reverse(watched), std::cmp::Reverse(changed(link)))
    });
    let shown = open.iter().take(PULL_REQUEST_PREVIEW).map(|link| {
        let watch = link.get("watch");
        let host = js::to_lower_case(js::trim(text(link, "host").unwrap_or_default()));
        json!({
            "host": host,
            "repository": link["repository"],
            "number": link["number"],
            "url": link["url"],
            "source": link["source"],
            "state": state(link),
            "watching": watch.is_some(),
            "watchStartedAt": watch.and_then(|watch| text(watch, "startedAt")),
        })
    });
    PullRequests {
        links: shown.collect(),
        visible: visible.len(),
        open: open.len(),
    }
}

/// One row of `t3_thread_list`.
pub(crate) fn row(view: &View<'_>, shell: &Value) -> Value {
    let id = text(shell, "id").unwrap_or_default();
    let title = text(shell, "title").unwrap_or_default();
    let selection = &shell["modelSelection"];
    let requests = pull_requests(list(shell, "pullRequests"));
    let mut fields = Fields::default();
    fields
        .set("threadId", id)
        .copy(shell, "projectId")
        .set("title", title)
        .set(
            "link",
            thread_link_for(view.caller, view.environment_id, id, title),
        )
        .copy(shell, "createdBy")
        .copy(shell, "creationSource")
        .set("status", status(shell))
        .copy(shell, "latestRunId")
        .set("providerInstanceId", selection["instanceId"].clone())
        .set("model", selection["model"].clone())
        .copy(shell, "runtimeMode")
        .copy(shell, "interactionMode")
        .copy(shell, "linkedPullRequest")
        .set("pullRequests", requests.links)
        .set("pullRequestCount", requests.visible)
        .set("openPullRequestCount", requests.open);
    settlement(&mut fields, shell);
    snooze(&mut fields, shell, view.now);
    let blocked = shell.get("blockedOnThreadWait") == Some(&Value::Bool(true));
    let lineage = &shell["lineage"];
    fields.set("pinned", present(shell, "pinnedAt").is_some());
    if view.caller.thread_groups {
        fields.maybe("group", present(shell, "group").cloned());
    }
    fields
        .set("blockedOnThreadWait", blocked)
        .set("pendingBackgroundTasks", background_tasks(shell))
        .set(
            "waitingForInput",
            present(shell, "pendingRuntimeRequest").is_some(),
        )
        .copy(lineage, "parentThreadId")
        .copy(lineage, "relationshipToParent")
        .maybe("readOnly", is_read_only(shell).then_some(true))
        .maybe("delegatedFrom", present(shell, "delegatedFrom").cloned())
        .maybe("archivedAt", present(shell, "archivedAt").cloned())
        .set("itemCount", shell["visibleItemCount"].clone())
        .copy(shell, "createdAt")
        .copy(shell, "updatedAt");
    fields.into_value()
}

fn records<T: serde::Serialize>(records: &[T]) -> Vec<Value> {
    records
        .iter()
        .filter_map(|record| talia_contracts::stored::to_value(record).ok())
        .collect()
}

/// The records `t3_thread_read` shows of a thread, as JSON.
pub(crate) struct Records {
    pub thread: Value,
    pub runs: Vec<Value>,
    pub requests: Vec<Value>,
    pub turns: Vec<Value>,
}

impl Records {
    pub fn of(found: &ThreadRecords) -> Self {
        Self {
            thread: talia_contracts::stored::to_value(&found.thread).unwrap_or_default(),
            runs: records(&found.runs),
            requests: records(&found.runtime_requests),
            turns: records(&found.provider_turns),
        }
    }

    /// `detailActiveRunId`.
    fn active_run(&self, shell: &Value) -> Value {
        if let Some(active) = present(shell, "activeRunId") {
            return active.clone();
        }
        if text(shell, "activityRunStatus") != Some("waiting") {
            return Value::Null;
        }
        if text(shell, "status") == Some("waiting") {
            return shell["latestRunId"].clone();
        }
        self.runs
            .iter()
            .filter(|run| text(run, "status") == Some("waiting"))
            .max_by_key(|run| run["ordinal"].as_i64())
            .map_or(Value::Null, |run| run["id"].clone())
    }

    /// Questions the user can still answer (`liveQuestionRequestIds`).
    fn live_questions(&self) -> Vec<Value> {
        let running = |turn: &Value| {
            let mut turns = self.turns.iter();
            turns.any(|it| it["id"] == *turn && it["status"] == "running")
        };
        self.requests
            .iter()
            .filter(|request| {
                request["status"] == "pending"
                    && request["kind"] == "user_input"
                    && request["responseCapability"]["type"] == "live"
                    && !request["providerTurnId"].is_null()
                    && running(&request["providerTurnId"])
            })
            .map(|request| request["id"].clone())
            .collect()
    }

    /// The last runs, newest first (`threadRun`).
    pub fn recent_runs(&self, limit: usize) -> Vec<Value> {
        let mut runs: Vec<&Value> = self.runs.iter().collect();
        runs.sort_by_key(|run| std::cmp::Reverse(run["ordinal"].as_i64()));
        runs.into_iter()
            .take(limit)
            .map(|run| {
                let turns = self.turns.iter().filter(|turn| {
                    !run["activeAttemptId"].is_null()
                        && turn["runAttemptId"] == run["activeAttemptId"]
                });
                let latest = turns.max_by_key(|turn| turn["ordinal"].as_i64());
                let mut fields = Fields::default();
                fields
                    .set("runId", run["id"].clone())
                    .copy(run, "ordinal")
                    .copy(run, "status")
                    .set(
                        "providerInstanceId",
                        run["modelSelection"]["instanceId"].clone(),
                    )
                    .set("model", run["modelSelection"]["model"].clone())
                    .maybe(
                        "executedModel",
                        latest.and_then(|turn| present(turn, "model").cloned()),
                    )
                    .copy(run, "requestedAt")
                    .copy(run, "startedAt")
                    .copy(run, "completedAt");
                fields.into_value()
            })
            .collect()
    }
}

/// The counts the head of a read shows, and whether it is the first page.
pub(crate) struct Counted {
    pub runs: usize,
    pub items: usize,
    pub first_page: bool,
}

/// The head of `t3_thread_read`.
pub(crate) fn detail(
    view: &View<'_>,
    records: &Records,
    shell: &Value,
    counted: &Counted,
) -> Value {
    let thread = &records.thread;
    let id = text(thread, "id").unwrap_or_default();
    let title = text(thread, "title").unwrap_or_default();
    let selection = &thread["modelSelection"];
    let mut fields = Fields::default();
    fields
        .set("threadId", id)
        .copy(thread, "projectId")
        .set("title", title)
        .set(
            "link",
            thread_link_for(view.caller, view.environment_id, id, title),
        )
        .copy(thread, "createdBy")
        .copy(thread, "creationSource")
        .set("status", status(shell))
        .copy(shell, "latestRunId")
        .set("activeRunId", records.active_run(shell))
        .set("providerInstanceId", selection["instanceId"].clone())
        .set("model", selection["model"].clone())
        .copy(thread, "runtimeMode")
        .copy(thread, "interactionMode")
        .copy(thread, "linkedPullRequest");
    let requests = pull_requests(list(thread, "pullRequests"));
    if requests.visible > 0 {
        if counted.first_page && requests.open > 0 {
            fields
                .set("pullRequests", requests.links)
                .set("pullRequestCount", requests.visible)
                .set("openPullRequestCount", requests.open);
        } else {
            fields.set("pullRequestCount", requests.visible);
        }
    }
    let regeneration = present(thread, "titleRegeneration").map(
        |running| json!({ "requestId": running["requestId"], "startedAt": running["startedAt"] }),
    );
    let lineage = &thread["lineage"];
    fields
        .set("titleRegeneration", regeneration)
        .maybe(
            "lastTitleRegeneration",
            present(thread, "lastTitleRegeneration").cloned(),
        )
        .copy(thread, "branch")
        .copy(thread, "worktreePath")
        .copy(lineage, "parentThreadId")
        .copy(lineage, "relationshipToParent")
        .maybe("readOnly", is_read_only(thread).then_some(true))
        .maybe("delegatedFrom", present(thread, "delegatedFrom").cloned())
        .set("runCount", counted.runs)
        .set("itemCount", counted.items);
    let pending = |request: &&Value| request["status"] == "pending";
    fields.set(
        "pendingRequestCount",
        records.requests.iter().filter(pending).count(),
    );
    let questions = records.live_questions();
    if !questions.is_empty() {
        fields.set("pendingQuestionRequestIds", questions);
    }
    fields.set("archived", present(thread, "archivedAt").is_some());
    settlement(&mut fields, thread);
    snooze(&mut fields, shell, view.now);
    fields.maybe("pinned", present(shell, "pinnedAt").map(|_| true));
    if view.caller.thread_groups {
        fields.maybe("group", present(shell, "group").cloned());
    }
    if shell.get("blockedOnThreadWait") == Some(&Value::Bool(true)) {
        fields.set("blockedOnThreadWait", true);
    }
    let tasks = background_tasks(shell);
    if !tasks.is_empty() {
        fields.set("pendingBackgroundTasks", tasks);
    }
    fields.copy(thread, "createdAt").copy(thread, "updatedAt");
    fields.into_value()
}
