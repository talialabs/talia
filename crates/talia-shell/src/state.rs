//! From one row of the thread query to its shell
//! (`shellThreadStateFromRow`, `shellFromState`).

use serde_json::{Map, Value, json};
use talia_model::Thread;
use talia_store::rusqlite::{self, Row, Statement};

use crate::ReadError;
use crate::background::{Item, Work, blocked_on_thread_wait};
use crate::read::json;
use crate::reply::is_tool_reply;
use crate::shell::{Shell, millis};

/// Where a run's columns are.
#[derive(Clone, Copy)]
struct RunAt {
    id: usize,
    requested_at: usize,
    started_at: usize,
    completed_at: usize,
    stop_requested: usize,
    background_wake: usize,
}

/// Where each column of the thread statement is, found once: by name, rusqlite
/// searches all of them for every value of every row.
pub(crate) struct Columns {
    thread_id: usize,
    payload: usize,
    inherits_history: usize,
    latest: RunAt,
    latest_status: usize,
    quiet_tools: usize,
    active_run_id: usize,
    active_run_status: usize,
    handoff_blocked: usize,
    activity_status: usize,
    activity_started_at: usize,
    runless_status: usize,
    runless_started_at: usize,
    last_error: usize,
    terminal_failure: usize,
    blocking: RunAt,
    blocking_failure: usize,
    pending_request: usize,
    pending_secret: usize,
    pending_link: usize,
    latest_user_message_at: usize,
    latest_authored_message_at: usize,
    has_actionable_plan: usize,
}

impl Columns {
    pub(crate) fn of(statement: &Statement<'_>) -> rusqlite::Result<Self> {
        let at = |name: &str| statement.column_index(name);
        let run = |prefix: &str| {
            let column = |name: &str| at(&format!("{prefix}_{name}"));
            Ok::<_, rusqlite::Error>(RunAt {
                id: column("id")?,
                requested_at: column("requested_at")?,
                started_at: column("started_at")?,
                completed_at: column("completed_at")?,
                stop_requested: column("stop_requested")?,
                background_wake: column("background_wake")?,
            })
        };
        Ok(Self {
            thread_id: at("thread_id")?,
            payload: at("payload_json")?,
            inherits_history: at("inherits_history")?,
            latest: RunAt {
                id: at("latest_run_id")?,
                ..run("latest_run")?
            },
            latest_status: at("latest_run_status")?,
            quiet_tools: at("latest_run_quiet_tools_json")?,
            active_run_id: at("active_run_id")?,
            active_run_status: at("active_run_status")?,
            handoff_blocked: at("handoff_blocked")?,
            activity_status: at("activity_run_status")?,
            activity_started_at: at("activity_run_started_at")?,
            runless_status: at("runless_work_status")?,
            runless_started_at: at("runless_work_started_at")?,
            last_error: at("last_error")?,
            terminal_failure: at("terminal_failure_payload_json")?,
            blocking: RunAt {
                id: at("blocking_run_id")?,
                ..run("blocking_run")?
            },
            blocking_failure: at("blocking_failure_payload_json")?,
            pending_request: at("pending_request_payload_json")?,
            pending_secret: at("pending_secret_request_payload_json")?,
            pending_link: at("pending_link_request_payload_json")?,
            latest_user_message_at: at("latest_user_message_at")?,
            latest_authored_message_at: at("latest_user_authored_message_at")?,
            has_actionable_plan: at("has_actionable_proposed_plan")?,
        })
    }
}

/// A run's columns, the latest one or the one that blocks the queue.
struct RunColumns {
    id: Option<String>,
    requested_at: Option<String>,
    started_at: Option<String>,
    completed_at: Option<String>,
    stop_requested: bool,
    background_wake: bool,
}

/// `ShellThreadRow`.
pub(crate) struct ThreadRow {
    pub thread_id: String,
    payload: String,
    pub inherits_history: bool,
    latest: RunColumns,
    latest_status: Option<String>,
    quiet_tools: Option<String>,
    pub active_run_id: Option<String>,
    pub active_run_status: Option<String>,
    handoff_blocked: bool,
    activity_status: Option<String>,
    activity_started_at: Option<String>,
    runless_status: Option<String>,
    runless_started_at: Option<String>,
    last_error: Option<String>,
    terminal_failure: Option<String>,
    blocking: RunColumns,
    blocking_failure: Option<String>,
    pending_request: Option<String>,
    pending_secret: Option<String>,
    pending_link: Option<String>,
    latest_user_message_at: Option<String>,
    latest_authored_message_at: Option<String>,
    has_actionable_plan: bool,
}

impl ThreadRow {
    pub(crate) fn read(row: &Row<'_>, columns: &Columns) -> rusqlite::Result<Self> {
        let flag = |at: usize| Ok::<_, rusqlite::Error>(row.get::<_, Option<i64>>(at)? == Some(1));
        let run = |at: &RunAt| {
            Ok::<_, rusqlite::Error>(RunColumns {
                id: row.get(at.id)?,
                requested_at: row.get(at.requested_at)?,
                started_at: row.get(at.started_at)?,
                completed_at: row.get(at.completed_at)?,
                stop_requested: flag(at.stop_requested)?,
                background_wake: flag(at.background_wake)?,
            })
        };
        Ok(Self {
            thread_id: row.get(columns.thread_id)?,
            payload: row.get(columns.payload)?,
            inherits_history: flag(columns.inherits_history)?,
            latest: run(&columns.latest)?,
            latest_status: row.get(columns.latest_status)?,
            quiet_tools: row.get(columns.quiet_tools)?,
            active_run_id: row.get(columns.active_run_id)?,
            active_run_status: row.get(columns.active_run_status)?,
            handoff_blocked: flag(columns.handoff_blocked)?,
            activity_status: row.get(columns.activity_status)?,
            activity_started_at: row.get(columns.activity_started_at)?,
            runless_status: row.get(columns.runless_status)?,
            runless_started_at: row.get(columns.runless_started_at)?,
            last_error: row.get(columns.last_error)?,
            terminal_failure: row.get(columns.terminal_failure)?,
            blocking: run(&columns.blocking)?,
            blocking_failure: row.get(columns.blocking_failure)?,
            pending_request: row.get(columns.pending_request)?,
            pending_secret: row.get(columns.pending_secret)?,
            pending_link: row.get(columns.pending_link)?,
            latest_user_message_at: row.get(columns.latest_user_message_at)?,
            latest_authored_message_at: row.get(columns.latest_authored_message_at)?,
            has_actionable_plan: flag(columns.has_actionable_plan)?,
        })
    }
}

fn text<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key).and_then(Value::as_str)
}

fn parsed(text: Option<&String>) -> Result<Option<Value>, ReadError> {
    text.map(|text| json(text)).transpose()
}

/// `shellStatusFromStoredRunStatus`.
fn shell_status(status: Option<&str>) -> &str {
    match status {
        None => "idle",
        Some(
            status @ ("preparing" | "queued" | "starting" | "running" | "waiting" | "completed"
            | "interrupted" | "failed" | "cancelled" | "rolled_back"),
        ) => status,
        Some(_) => "failed",
    }
}

/// The failure of an `error` item, if it is the thread's current one
/// (`orchestrationV2ThreadError.ts`): a session error that says something else
/// replaces it.
fn current_failure<'a>(item: Option<&'a Value>, session: Option<&str>) -> Option<&'a Value> {
    let failure = item
        .filter(|item| text(item, "type") == Some("error"))
        .and_then(|item| item.get("failure"))?;
    session
        .is_none_or(|error| text(failure, "message") == Some(error))
        .then_some(failure)
}

/// `quietRunFromToolsJson`.
fn quiet(tools: Option<&str>) -> bool {
    let Some(tools) = tools else {
        return false;
    };
    let Ok(Value::Array(tools)) = talia_json::from_str::<Value>(tools) else {
        return false;
    };
    !tools.iter().any(|tool| {
        is_tool_reply(
            text(tool, "toolName"),
            tool.get("output").unwrap_or(&Value::Null),
        )
    })
}

/// `secretRequestAsPendingInput`: a waiting card asks the user as a question.
fn card_as_request(card: &Value) -> Option<Value> {
    let kind = text(card, "type");
    if !matches!(kind, Some("secret_request" | "link_request")) || text(card, "nodeId").is_none() {
        return None;
    }
    Some(json!({
        "id": text(card, "id")?,
        "kind": "user_input",
        "createdAt": text(card, "startedAt").or_else(|| text(card, "updatedAt"))?,
        "blocking": true,
        "userOnly": true,
    }))
}

fn pending_request(row: &ThreadRow) -> Result<Option<Value>, ReadError> {
    let at = |value: &Value, key: &str| text(value, key).and_then(millis);
    let moved_on = row.latest_authored_message_at.as_deref().and_then(millis);
    let mut newest: Option<Value> = None;
    for card in [&row.pending_secret, &row.pending_link] {
        let Some(card) = parsed(card.as_ref())? else {
            continue;
        };
        let asked = at(&card, "startedAt").or_else(|| at(&card, "updatedAt"));
        if text(&card, "type") == Some("link_request")
            && moved_on
                .zip(asked)
                .is_some_and(|(moved, asked)| moved > asked)
        {
            continue;
        }
        if newest
            .as_ref()
            .is_none_or(|other| at(&card, "updatedAt") > at(other, "updatedAt"))
        {
            newest = Some(card);
        }
    }
    let request = parsed(row.pending_request.as_ref())?.map(|request| {
        let blocking = request
            .get("responseCapability")
            .and_then(|c| text(c, "type"))
            != Some("message");
        json!({
            "id": request.get("id"),
            "kind": request.get("kind"),
            "createdAt": request.get("createdAt"),
            "blocking": blocking,
        })
    });
    if request
        .as_ref()
        .is_some_and(|r| text(r, "kind") != Some("user_input"))
    {
        return Ok(request);
    }
    let card = newest.as_ref().and_then(card_as_request);
    Ok(match (request, card) {
        (request, None) => request,
        (Some(request), Some(card)) if at(&card, "createdAt") < at(&request, "createdAt") => {
            Some(request)
        }
        (_, card) => card,
    })
}

/// The link a thread written before `pullRequests` had. Upstream also reads
/// the repository out of the address for each forge it knows; here the stored
/// repository is taken as it stands.
fn legacy_link(linked: &Value) -> Option<Value> {
    let url = text(linked, "url")?;
    let host = url::Url::parse(url)
        .ok()
        .and_then(|url| url.host_str().map(str::to_lowercase))
        .unwrap_or_else(|| "unknown".to_owned());
    Some(json!({
        "host": host,
        "repository": text(linked, "repository")?.trim().to_lowercase(),
        "number": linked.get("number")?,
        "url": url,
        "source": "manual",
        "linkedAt": "1970-01-01T00:00:00.000Z",
        "snapshot": null,
        "stack": null,
    }))
}

/// Keys of the thread the shell always carries, `null` when the thread has no
/// value.
const COPIED: [&str; 30] = [
    "createdBy",
    "creationSource",
    "id",
    "projectId",
    "title",
    "providerInstanceId",
    "modelSelection",
    "runtimeMode",
    "interactionMode",
    "branch",
    "worktreePath",
    "lineage",
    "forkedFrom",
    "activeProviderThreadId",
    "createdAt",
    "updatedAt",
    "archivedAt",
    "settledOverride",
    "settledAt",
    "unsettledAt",
    "snoozedUntil",
    "snoozedAt",
    "pinnedAt",
    "autoSettleDisabledAt",
    "pinOrderKey",
    "lastVisitedAt",
    "opens",
    "titleRegeneration",
    "lastTitleRegeneration",
    "limitRecovery",
];

/// Keys the shell carries only if the thread has them.
const OPTIONAL: [&str; 10] = [
    "linkedPullRequest",
    "branchPullRequest",
    "issues",
    "activeOrderKey",
    "historyOrigin",
    "linkOrigin",
    "delegatedFrom",
    "workflowRun",
    "handoff",
    "toolOverrides",
];

/// More keys than a shell has, so that its map is not rebuilt as it grows.
const SHELL_KEYS: usize = 64;

pub(crate) fn shell_from_row(
    row: &ThreadRow,
    provider_threads: &[Value],
    items: &[Item],
    item_count: i64,
    visible_item_count: i64,
) -> Result<Shell, ReadError> {
    // Decoded as upstream decodes it, so that defaults are filled in.
    let thread: Thread = talia_json::from_str(&row.payload)?;
    let Value::Object(mut thread) = serde_json::to_value(thread)? else {
        return Err(ReadError::Statement("a thread that is not an object"));
    };
    // The values move from the thread into the shell; only its keys are new.
    let mut shell = Map::with_capacity(SHELL_KEYS);
    for key in COPIED {
        let value = thread.remove(key).unwrap_or(Value::Null);
        shell.insert(key.to_owned(), value);
    }
    let deleted_at = thread.remove("deletedAt").unwrap_or(Value::Null);
    shell.insert("deletedAt".to_owned(), deleted_at);
    for key in OPTIONAL {
        if let Some(value) = thread.remove(key) {
            shell.insert(key.to_owned(), value);
        }
    }
    if shell
        .get("activeOrderKey")
        .is_some_and(|key| !key.is_null())
    {
        let at = thread.remove("activeOrderAt");
        shell.insert("activeOrderAt".to_owned(), at.unwrap_or(Value::Null));
    }
    let stored_links = thread.remove("pullRequests");
    let has_stored_links = stored_links.is_some();
    let links = stored_links.unwrap_or_else(|| {
        let linked = shell.get("linkedPullRequest").and_then(legacy_link);
        linked.into_iter().collect()
    });
    shell.insert("pullRequests".to_owned(), links);
    if let Some(group) = thread.remove("group").filter(|group| !group.is_null()) {
        shell.insert("group".to_owned(), group);
    }
    if let Some(tags) = thread.remove("tags")
        && tags.as_array().is_some_and(|tags| !tags.is_empty())
    {
        shell.insert("tags".to_owned(), tags);
    }
    let mut set = |key: &str, value: Value| {
        shell.insert(key.to_owned(), value);
    };
    let guest_messages = thread
        .get("guestShare")
        .and_then(|share| share.get("messages"))
        .and_then(Value::as_array);
    let pending_guests = guest_messages.map_or(0, |messages| {
        let pending = messages
            .iter()
            .filter(|m| text(m, "status") == Some("pending"));
        pending.count()
    });
    set("pendingGuestMessageCount", pending_guests.into());

    let mut latest = &row.latest;
    let mut status = shell_status(row.latest_status.as_deref());
    let mut latest_quiet = quiet(row.quiet_tools.as_deref());
    let mut failure_item = parsed(row.terminal_failure.as_ref())?;
    let session_error = row.last_error.as_deref();
    if row.blocking.id.is_some()
        && let Some(blocking) = row
            .blocking_failure
            .as_deref()
            .and_then(|item| talia_json::from_str::<Value>(item).ok())
        && current_failure(Some(&blocking), session_error)
            .and_then(|failure| text(failure, "class"))
            == Some("usage_limit")
    {
        failure_item = Some(blocking);
        latest = &row.blocking;
        latest_quiet = false;
        status = "failed";
    }

    set("latestRunId", latest.id.clone().into());
    set("latestRunRequestedAt", latest.requested_at.clone().into());
    set("latestRunStartedAt", latest.started_at.clone().into());
    set("latestRunCompletedAt", latest.completed_at.clone().into());
    set("latestRunStopRequested", latest.stop_requested.into());
    set("latestRunBackgroundWake", latest.background_wake.into());
    set("latestRunQuiet", latest_quiet.into());
    set("activeRunId", row.active_run_id.clone().into());
    let running = row
        .active_run_id
        .as_deref()
        .filter(|_| row.active_run_status.as_deref() == Some("running"));
    set(
        "blockedOnThreadWait",
        running
            .is_some_and(|run| blocked_on_thread_wait(run, items))
            .into(),
    );
    if row.handoff_blocked {
        set("handoffBlocked", true.into());
    }

    let run_activity = row
        .activity_status
        .as_deref()
        .filter(|s| matches!(*s, "preparing" | "starting" | "running" | "waiting"));
    let runless_activity = match (run_activity, row.runless_status.as_deref()) {
        (None, Some("pending")) => Some("starting"),
        (None, Some(status @ ("running" | "waiting"))) => Some(status),
        _ => None,
    };
    set(
        "activityRunStatus",
        run_activity.or(runless_activity).into(),
    );
    let activity_started = match runless_activity {
        Some(_) => &row.runless_started_at,
        None => &row.activity_started_at,
    };
    set("activityRunStartedAt", activity_started.clone().into());
    set("status", status.into());

    let failure = current_failure(failure_item.as_ref(), session_error);
    let field = |key| failure.and_then(|f| f.get(key)).filter(|v| !v.is_null());
    let message = session_error.map(Value::from);
    set(
        "lastError",
        message.or_else(|| field("message").cloned()).into(),
    );
    set("lastErrorClass", field("class").cloned().into());
    set("lastErrorCode", field("code").cloned().into());
    let usage_limit = failure.and_then(|f| text(f, "class")) == Some("usage_limit");
    set(
        "usageLimitResetAt",
        field("resetAt").filter(|_| usage_limit).cloned().into(),
    );
    set("pendingRuntimeRequest", pending_request(row)?.into());
    set("latestVisibleMessage", Value::Null);
    set(
        "latestUserMessageAt",
        row.latest_user_message_at.clone().into(),
    );
    set(
        "latestUserAuthoredMessageAt",
        row.latest_authored_message_at.clone().into(),
    );
    set("hasActionableProposedPlan", row.has_actionable_plan.into());

    let active_provider_thread = shell.get("activeProviderThreadId").and_then(Value::as_str);
    let work = Work {
        provider_threads,
        items,
        latest_run: latest
            .id
            .as_deref()
            .filter(|_| status != "idle")
            .map(|id| (id, status)),
        active_provider_thread,
        has_active_run: row.active_run_id.is_some(),
        pull_requests: has_stored_links
            .then(|| shell.get("pullRequests"))
            .flatten(),
    };
    let tasks = work.pending_tasks();
    let subagents = work.running_subagents();
    let goal = provider_threads
        .iter()
        .find(|p| active_provider_thread.is_some() && text(p, "id") == active_provider_thread)
        .and_then(|p| p.get("goal"))
        .cloned();
    let mut set = |key: &str, value: Value| {
        shell.insert(key.to_owned(), value);
    };
    if subagents > 0 || tasks.iter().any(|t| text(t, "kind") == Some("subagent")) {
        set("runningSubagentCount", subagents.into());
    }
    set("pendingBackgroundTasks", tasks.into());

    let mut own: Vec<&Value> = provider_threads
        .iter()
        .filter(|provider| {
            text(provider, "appThreadId") == Some(row.thread_id.as_str())
                && provider.get("ownerNodeId").is_none_or(Value::is_null)
        })
        .collect();
    own.sort_by_key(|provider| {
        (
            text(provider, "createdAt").and_then(millis),
            text(provider, "id").unwrap_or_default(),
        )
    });
    let mut history: Vec<&str> = Vec::new();
    for provider in own {
        if let Some(instance) = text(provider, "providerInstanceId")
            && !history.contains(&instance)
        {
            history.push(instance);
        }
    }
    set("providerInstanceHistory", json!(history));
    set("goal", goal.into());
    set("itemCount", item_count.into());
    set("visibleItemCount", visible_item_count.into());
    Ok(Shell(shell))
}
