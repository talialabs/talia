//! Reading threads: `list`, `show`, and the timeline they and `--wait` read.

use serde_json::{Map, Value, json};

use super::{Tools, items, print_json, project, text};
use crate::failure::Failure;

const PAGE: u64 = 100;
const ITEM_CHARS: u64 = 20_000;

/// The statuses a run ends in.
pub(crate) fn has_ended(status: &str) -> bool {
    [
        "completed",
        "failed",
        "cancelled",
        "interrupted",
        "rolled_back",
    ]
    .contains(&status)
}

/// Thread results preview at most 5 open pull requests; `--json` prints every
/// linked one.
async fn with_pull_requests(tools: &mut Tools<'_>, mut thread: Value) -> Result<Value, Failure> {
    let preview = items(&thread, "pullRequests").to_vec();
    let count = thread
        .get("pullRequestCount")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    if count <= u64::try_from(preview.len()).unwrap_or(u64::MAX) {
        return Ok(thread);
    }
    let id = text(&thread, "threadId").to_owned();
    let mut linked = Vec::new();
    let mut cursor: Option<Value> = None;
    loop {
        let mut arguments = json!({ "threadId": id });
        if let (Some(cursor), Some(arguments)) = (cursor.take(), arguments.as_object_mut()) {
            arguments.insert("cursor".to_owned(), cursor);
        }
        let page = tools.call("list_thread_pull_requests", arguments).await?;
        linked.extend_from_slice(items(&page, "pullRequests"));
        cursor = page
            .get("nextCursor")
            .filter(|next| !next.is_null())
            .cloned();
        if cursor.is_none() {
            break;
        }
    }
    let key = |pull: &Value| {
        format!(
            "{}/{}#{}",
            text(pull, "host"),
            text(pull, "repository"),
            pull.get("number").cloned().unwrap_or_default()
        )
    };
    let all: Vec<Value> = linked
        .into_iter()
        .map(|mut pull| {
            let known = preview.iter().find(|known| key(known) == key(&pull));
            if let Some(known) = known {
                return known.clone();
            }
            if let Some(pull) = pull.as_object_mut() {
                pull.shift_remove("watchStartedAt");
                pull.insert("watchStartedAt".to_owned(), Value::Null);
            }
            pull
        })
        .collect();
    if let Some(thread) = thread.as_object_mut() {
        thread.insert("pullRequests".to_owned(), Value::Array(all));
    }
    Ok(thread)
}

pub(crate) async fn list(
    tools: &mut Tools<'_>,
    identifier: &str,
    as_json: bool,
) -> Result<(), Failure> {
    let project = project::resolve(tools, identifier).await?;
    let mut threads = Vec::new();
    let mut cursor = Some(json!(0));
    while let Some(at) = cursor {
        let page = tools
            .call(
                "t3_thread_list",
                json!({
                    "projectId": project.id,
                    "includeSubagents": true,
                    "limit": 100,
                    "cursor": at,
                }),
            )
            .await?;
        threads.extend(
            items(&page, "threads")
                .iter()
                .filter(|thread| text(thread, "relationshipToParent") != "subagent")
                .cloned(),
        );
        cursor = page
            .get("nextCursor")
            .filter(|next| !next.is_null())
            .cloned();
    }
    if as_json {
        let mut full = Vec::with_capacity(threads.len());
        for thread in threads {
            full.push(with_pull_requests(tools, thread).await?);
        }
        return print_json(&Value::Array(full));
    }
    for thread in &threads {
        let status = if thread.get("waitingForInput").and_then(Value::as_bool) == Some(true) {
            "needs input"
        } else {
            text(thread, "status")
        };
        crate::print(&format!(
            "{}  {status:<11}  {}",
            text(thread, "threadId"),
            text(thread, "title")
        ));
    }
    Ok(())
}

fn read_arguments(thread: &str, extra: Value) -> Value {
    let mut arguments = Map::from_iter([("threadId".to_owned(), Value::from(thread))]);
    if let Value::Object(extra) = extra {
        arguments.extend(extra);
    }
    Value::Object(arguments)
}

fn next_position(page: &Value) -> Option<i64> {
    page.get("nextPosition").and_then(Value::as_i64)
}

fn has_more(page: &Value) -> bool {
    page.get("hasMore").and_then(Value::as_bool) == Some(true)
}

/// Every item of a timeline view, oldest first.
pub(crate) async fn timeline(
    tools: &mut Tools<'_>,
    thread: &str,
    view: &str,
) -> Result<Vec<Value>, Failure> {
    let mut all = Vec::new();
    let mut after = -1;
    loop {
        let extra = json!({
            "view": view,
            "limit": PAGE,
            "maxCharsPerItem": ITEM_CHARS,
            "runLimit": 1,
            "afterPosition": after,
        });
        let page = tools
            .call("t3_thread_read", read_arguments(thread, extra))
            .await?;
        all.extend_from_slice(items(&page, "items"));
        match next_position(&page) {
            Some(next) if has_more(&page) => after = next,
            _ => return Ok(all),
        }
    }
}

/// After a reconnect, the provider's withdrawn draft can sort after the reply
/// that replaced it.
pub(crate) fn is_withdrawn(item: &Value) -> bool {
    text(item, "type") == "assistant_message"
        && text(item, "status") == "cancelled"
        && item.get("text").and_then(Value::as_str) == Some("")
}

fn position(item: &Value) -> i64 {
    item.get("position").and_then(Value::as_i64).unwrap_or(0)
}

/// Later pages leave out what only the first carries, such as the previews of
/// pull requests.
fn merge(thread: &mut Value, newer: Option<&Value>) {
    if let (Some(thread), Some(Value::Object(newer))) = (thread.as_object_mut(), newer) {
        for (name, value) in newer {
            thread.insert(name.clone(), value.clone());
        }
    }
}

/// The thread and its latest `count` user and assistant messages, oldest
/// first. Positions count every item, so the read starts near the end and
/// widens backward only while tool and plan items leave too few messages.
async fn latest(
    tools: &mut Tools<'_>,
    thread_id: &str,
    count: usize,
) -> Result<(Value, Vec<Value>), Failure> {
    let extra = json!({ "limit": 1, "runLimit": 1 });
    let first = tools
        .call("t3_thread_read", read_arguments(thread_id, extra))
        .await?;
    let mut thread = first.get("thread").cloned().unwrap_or_default();
    if count == 0 {
        return Ok((thread, Vec::new()));
    }
    let mut messages: Vec<Value> = Vec::new();
    // The newest window has no upper bound, so items added since the first
    // read are still shown.
    let mut before: Option<i64> = None;
    let mut start = thread.get("itemCount").and_then(Value::as_i64).unwrap_or(0);
    let mut span = i64::try_from(count).unwrap_or(i64::MAX).max(100);
    loop {
        let end = before;
        start = start.saturating_sub(span).max(0);
        let mut window = Vec::new();
        let mut after = start - 1;
        loop {
            let extra = json!({
                "view": "messages",
                "limit": PAGE,
                "maxCharsPerItem": ITEM_CHARS,
                "runLimit": 1,
                "afterPosition": after,
            });
            let page = tools
                .call("t3_thread_read", read_arguments(thread_id, extra))
                .await?;
            window.extend(
                items(&page, "items")
                    .iter()
                    .filter(|item| {
                        ["user_message", "assistant_message"].contains(&text(item, "type"))
                            && !is_withdrawn(item)
                            && end.is_none_or(|end| position(item) < end)
                    })
                    .cloned(),
            );
            merge(&mut thread, page.get("thread"));
            after = next_position(&page).unwrap_or(i64::MAX);
            if !has_more(&page) || end.is_some_and(|end| after >= end - 1) || after == i64::MAX {
                break;
            }
        }
        window.append(&mut messages);
        messages = window;
        before = Some(start);
        span = span.saturating_mul(2);
        if messages.len() >= count || start == 0 {
            break;
        }
    }
    let skipped = messages.len().saturating_sub(count);
    Ok((thread, messages.split_off(skipped)))
}

/// The text of an item, also past what one read carries of it.
async fn full_text(tools: &mut Tools<'_>, thread: &str, item: &Value) -> Result<String, Failure> {
    let mut all = text(item, "text").to_owned();
    let next = |item: &Value| {
        let truncated = item.get("textTruncated").and_then(Value::as_bool) == Some(true);
        item.get("nextTextOffset")
            .and_then(Value::as_u64)
            .filter(|_| truncated)
    };
    let id = text(item, "itemId").to_owned();
    let mut offset = next(item);
    while let Some(at) = offset {
        let extra = json!({
            "itemId": id,
            "textOffset": at,
            "runLimit": 1,
            "maxCharsPerItem": ITEM_CHARS,
        });
        let page = tools
            .call("t3_thread_read", read_arguments(thread, extra))
            .await?;
        let chunk = items(&page, "items")
            .iter()
            .find(|chunk| text(chunk, "itemId") == id);
        let Some(chunk) = chunk else {
            break;
        };
        all.push_str(text(chunk, "text"));
        offset = next(chunk);
    }
    Ok(all)
}

/// The run's last item of `kind`: its last assistant message, or its last
/// error when it did not complete.
pub(crate) async fn run_result(
    tools: &mut Tools<'_>,
    thread: &str,
    run: &str,
    kind: &str,
) -> Result<Option<String>, Failure> {
    let view = if kind == "assistant_message" {
        "messages"
    } else {
        "activity"
    };
    let all = timeline(tools, thread, view).await?;
    let found = all.iter().rev().find(|item| {
        text(item, "runId") == run && text(item, "type") == kind && !is_withdrawn(item)
    });
    match found {
        Some(item) => Ok(Some(full_text(tools, thread, item).await?)),
        None => Ok(None),
    }
}

pub(crate) async fn show(
    tools: &mut Tools<'_>,
    thread_id: &str,
    count: usize,
    as_json: bool,
) -> Result<(), Failure> {
    let (thread, found) = latest(tools, thread_id, count).await?;
    let mut messages = Vec::with_capacity(found.len());
    for item in &found {
        let written = full_text(tools, thread_id, item).await?;
        let role = if text(item, "type") == "assistant_message" {
            "assistant"
        } else if text(item, "createdBy") == "system" {
            "system"
        } else {
            "user"
        };
        messages.push(json!({
            "role": role,
            "runId": item.get("runId").cloned().unwrap_or_default(),
            "text": written,
        }));
    }
    // The latest run's last error once it ended without completing.
    let status = text(&thread, "status");
    let failed = !["idle", "completed"].contains(&status) && has_ended(status);
    let error = match thread.get("latestRunId").and_then(Value::as_str) {
        Some(run) if failed => {
            let (id, run) = (text(&thread, "threadId").to_owned(), run.to_owned());
            run_result(tools, &id, &run, "error").await?
        }
        _ => None,
    };
    if as_json {
        let thread = with_pull_requests(tools, thread).await?;
        return print_json(&json!({ "thread": thread, "messages": messages, "error": error }));
    }
    crate::print(text(&thread, "title"));
    crate::print(&format!(
        "{}  {}  {}/{}",
        text(&thread, "threadId"),
        text(&thread, "status"),
        text(&thread, "providerInstanceId"),
        text(&thread, "model")
    ));
    if let Some(worktree) = thread.get("worktreePath").and_then(Value::as_str) {
        let branch = thread.get("branch").and_then(Value::as_str);
        crate::print(&format!("{}  {worktree}", branch.unwrap_or("(no branch)")));
    }
    let waiting = thread
        .get("pendingRequestCount")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    if waiting > 0 {
        crate::print(&format!("Waiting for {waiting} answer(s)."));
    }
    if let Some(error) = error {
        crate::print(&format!("Error: {error}"));
    }
    for entry in &messages {
        crate::print(&format!(
            "\n[{}]\n{}",
            text(entry, "role"),
            text(entry, "text")
        ));
    }
    Ok(())
}
