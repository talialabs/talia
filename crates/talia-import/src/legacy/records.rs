//! An old row as the records of today (`importedThread`, `messageEvents`). A
//! column that does not read loses only itself, never the thread or a message.

use serde_json::{Value, json};
use talia_fold::{PullRequestKey, pull_request_key, pull_request_links};
use talia_model::*;
use talia_prims::DateTimeUtc;
use talia_store::rusqlite::{self, Row};

use super::Error;

/// Before the id of every event and item the import makes.
pub(super) const PREFIX: &str = "migration:v1";

/// The model of a thread whose own does not read (`DEFAULT_MODEL`,
/// `contracts/src/model.ts:140`).
const DEFAULT_MODEL: &str = "gpt-6.3-astra";

/// A row of `projection_threads` with its pull requests.
pub(super) struct ThreadRow {
    pub thread_id: String,
    project_id: String,
    title: String,
    model_selection_json: Option<String>,
    runtime_mode: String,
    interaction_mode: String,
    branch: Option<String>,
    worktree_path: Option<String>,
    created_at: String,
    pub updated_at: String,
    archived_at: Option<String>,
    settled_override: Option<String>,
    settled_at: Option<String>,
    unsettled_at: Option<String>,
    snoozed_until: Option<String>,
    snoozed_at: Option<String>,
    pinned_at: Option<String>,
    auto_settle_disabled_at: Option<String>,
    pin_order_key: Option<String>,
    pull_requests_json: Option<String>,
    linked_pull_request_json: Option<String>,
    branch_pull_request_json: Option<String>,
    active_order_key: Option<String>,
    deleted_at: Option<String>,
}

/// The columns of [`ThreadRow`], of a `projection_threads` named `thread`.
pub(super) const THREAD_COLUMNS: &str = "
  thread.thread_id,
  thread.project_id,
  thread.title,
  thread.model_selection_json,
  thread.runtime_mode,
  thread.interaction_mode,
  thread.branch,
  thread.worktree_path,
  thread.created_at,
  thread.updated_at,
  thread.archived_at,
  thread.settled_override,
  thread.settled_at,
  thread.unsettled_at,
  thread.snoozed_until,
  thread.snoozed_at,
  thread.pinned_at,
  thread.auto_settle_disabled_at,
  thread.pin_order_key,
  (SELECT json_group_array(json_object('host', pr.host, 'repository', pr.repository, 'number', pr.number, 'url', pr.url, 'source', pr.source, 'linkedAt', pr.linked_at, 'snapshot', json(pr.snapshot_json), 'stack', json(pr.stack_json))) FROM projection_thread_pull_requests pr WHERE pr.thread_id = thread.thread_id) AS pull_requests_json,
  thread.linked_pull_request_json,
  thread.branch_pull_request_json,
  thread.active_order_key,
  thread.deleted_at";

impl ThreadRow {
    pub fn read(row: &Row) -> rusqlite::Result<Self> {
        Ok(Self {
            thread_id: row.get("thread_id")?,
            project_id: row.get("project_id")?,
            title: row.get("title")?,
            model_selection_json: row.get("model_selection_json")?,
            runtime_mode: row.get("runtime_mode")?,
            interaction_mode: row.get("interaction_mode")?,
            branch: row.get("branch")?,
            worktree_path: row.get("worktree_path")?,
            created_at: row.get("created_at")?,
            updated_at: row.get("updated_at")?,
            archived_at: row.get("archived_at")?,
            settled_override: row.get("settled_override")?,
            settled_at: row.get("settled_at")?,
            unsettled_at: row.get("unsettled_at")?,
            snoozed_until: row.get("snoozed_until")?,
            snoozed_at: row.get("snoozed_at")?,
            pinned_at: row.get("pinned_at")?,
            auto_settle_disabled_at: row.get("auto_settle_disabled_at")?,
            pin_order_key: row.get("pin_order_key")?,
            pull_requests_json: row.get("pull_requests_json")?,
            linked_pull_request_json: row.get("linked_pull_request_json")?,
            branch_pull_request_json: row.get("branch_pull_request_json")?,
            active_order_key: row.get("active_order_key")?,
            deleted_at: row.get("deleted_at")?,
        })
    }
}

/// A row of `projection_thread_messages` and its place among those of its
/// thread.
pub(super) struct MessageRow {
    pub message_id: String,
    pub role: String,
    pub text: String,
    pub attachments_json: Option<String>,
    pub context_json: Option<String>,
    pub is_streaming: i64,
    pub created_at: String,
    pub updated_at: String,
    pub ordinal: i64,
}

/// `TurnItemId` of the item an old message becomes.
pub(super) fn item_id(message_id: &str) -> String {
    format!("{PREFIX}:turn-item:{message_id}")
}

/// What a JSON column holds, if upstream's schema `name` takes it.
fn decoded(name: &'static str, column: Option<&str>) -> Result<Option<Value>, Error> {
    let schema = talia_schema::schema(name).ok_or(Error::NoSchema(name))?;
    let parsed = column.and_then(|text| talia_json::from_str::<Value>(text).ok());
    Ok(parsed.and_then(|value| schema.decode(&value).ok()))
}

/// Like [`decoded`], for an array: one element that does not read loses all.
fn decoded_each(name: &'static str, column: Option<&str>) -> Result<Vec<Value>, Error> {
    let schema = talia_schema::schema(name).ok_or(Error::NoSchema(name))?;
    let parsed = column.and_then(|text| talia_json::from_str::<Vec<Value>>(text).ok());
    let decoded = parsed.and_then(|items| {
        let each = items.iter().map(|item| schema.decode(item).ok());
        each.collect::<Option<Vec<_>>>()
    });
    Ok(decoded.unwrap_or_default())
}

/// `dateTimeOr`: old rows can hold times that do not parse.
fn time_or(value: Option<&str>, fallback: Timestamp) -> Timestamp {
    let parsed = value.and_then(DateTimeUtc::parse);
    parsed
        .and_then(|time| Timestamp::from_epoch_millis(time.millis()))
        .unwrap_or(fallback)
}

/// `nullableDateTime`: a marker that does not parse stays set.
fn marker(value: Option<&str>, fallback: Timestamp) -> Option<Timestamp> {
    value.map(|value| time_or(Some(value), fallback))
}

fn trimmed(value: Option<&str>) -> Option<&str> {
    value
        .map(talia_prims::js::trim)
        .filter(|value| !value.is_empty())
}

/// `threadPullRequestKeyOf`.
fn key_of(link: &PullRequestLink) -> PullRequestKey {
    pull_request_key(&link.host, &link.repository, link.number, Some(&link.url))
}

/// `importedThread`.
pub(super) fn thread(row: &ThreadRow, imported_at: Timestamp) -> Result<Thread, Error> {
    let created_at = time_or(
        Some(&row.created_at),
        time_or(Some(&row.updated_at), imported_at),
    );
    let updated_at = time_or(Some(&row.updated_at), created_at);
    let selection = decoded("ModelSelection", row.model_selection_json.as_deref())?
        .unwrap_or_else(|| json!({ "instanceId": "codex", "model": DEFAULT_MODEL }));
    let linked = decoded(
        "ThreadLinkedPullRequest",
        row.linked_pull_request_json.as_deref(),
    )?;
    let branch_linked = decoded(
        "ThreadLinkedPullRequest",
        row.branch_pull_request_json.as_deref(),
    )?;
    let links = decoded_each("ThreadPullRequestLink", row.pull_requests_json.as_deref())?;
    let title = match talia_prims::js::trim(&row.title) {
        "" => "Untitled thread",
        _ => &row.title,
    };
    let runtime_mode = match row.runtime_mode.as_str() {
        mode @ ("approval-required" | "auto-accept-edits" | "auto" | "full-access") => mode,
        _ => "full-access",
    };
    let interaction_mode = match row.interaction_mode.as_str() {
        "plan" => "plan",
        _ => "default",
    };
    let settled_override = row
        .settled_override
        .as_deref()
        .filter(|value| matches!(*value, "settled" | "active"));
    let mut thread: Thread = serde_json::from_value(json!({
        "createdBy": "system",
        "creationSource": "server",
        "id": row.thread_id,
        "projectId": row.project_id,
        "title": title,
        "providerInstanceId": selection["instanceId"],
        "modelSelection": selection,
        "runtimeMode": runtime_mode,
        "interactionMode": interaction_mode,
        "branch": trimmed(row.branch.as_deref()),
        "worktreePath": trimmed(row.worktree_path.as_deref()),
        "linkedPullRequest": linked,
        "branchPullRequest": branch_linked,
        "activeOrderKey": trimmed(row.active_order_key.as_deref()),
        "activeProviderThreadId": null,
        "historyOrigin": "v1_import",
        "lineage": {
            "parentThreadId": null,
            "relationshipToParent": null,
            "rootThreadId": row.thread_id,
        },
        "forkedFrom": null,
        "createdAt": created_at,
        "updatedAt": updated_at,
        "archivedAt": marker(row.archived_at.as_deref(), updated_at),
        "settledOverride": settled_override,
        "settledAt": marker(row.settled_at.as_deref(), updated_at),
        "unsettledAt": marker(row.unsettled_at.as_deref(), updated_at),
        "snoozedUntil": marker(row.snoozed_until.as_deref(), updated_at),
        "snoozedAt": marker(row.snoozed_at.as_deref(), updated_at),
        "pinnedAt": marker(row.pinned_at.as_deref(), updated_at),
        "autoSettleDisabledAt": marker(row.auto_settle_disabled_at.as_deref(), updated_at),
        "pinOrderKey": trimmed(row.pin_order_key.as_deref()),
        "lastVisitedAt": null,
        "deletedAt": marker(row.deleted_at.as_deref(), updated_at),
    }))?;
    // The one link of the old way joins the list, unless it is there.
    let single = pull_request_links(&thread).into_iter().next();
    let mut links: Vec<PullRequestLink> = serde_json::from_value(Value::Array(links))?;
    if let Some(single) = single
        && !links.iter().any(|link| key_of(link) == key_of(&single))
    {
        links.push(single);
    }
    thread.pull_requests = Some(Some(links));
    Ok(thread)
}

/// The fields that shells of an older upstream do not have, from the old row
/// (`reconcileShells`, the repair). `None` when the shell does not read.
pub(super) fn repaired(
    payload: &str,
    row: &ThreadRow,
    now: Timestamp,
) -> Result<Option<Thread>, Error> {
    let Some(current) = decoded("OrchestrationV2AppThread", Some(payload))? else {
        return Ok(None);
    };
    let legacy = thread(row, now)?;
    let mut thread: Thread = serde_json::from_value(current)?;
    let pull_requests = thread.pull_requests.is_none();
    let linked = thread.linked_pull_request.clone();
    macro_rules! fill {
        ($($field:ident),*) => {
            $(if thread.$field.is_none() {
                thread.$field = legacy.$field.clone();
            })*
        };
    }
    fill!(
        pinned_at,
        auto_settle_disabled_at,
        pin_order_key,
        snoozed_until,
        snoozed_at,
        unsettled_at,
        linked_pull_request,
        branch_pull_request,
        active_order_key
    );
    if pull_requests {
        let old = legacy.pull_requests.clone().flatten().unwrap_or_default();
        let links = if matches!(linked, Some(None)) {
            Vec::new()
        } else if !old.is_empty() {
            old
        } else {
            // `thread` has the link of the shell, or else the row's.
            pull_request_links(&thread)
        };
        thread.pull_requests = Some(Some(links));
    }
    Ok(Some(thread))
}

pub(super) fn event(
    id: String,
    thread_id: &ThreadId,
    occurred_at: Timestamp,
    body: EventBody,
) -> Result<Event, Error> {
    let draft = EventDraft::new(thread_id.clone(), occurred_at, body);
    Ok(draft.with_id(EventId::new(id)?))
}

/// `messageEvents`: the message and its place in the conversation.
pub(super) fn message_events(
    thread_id: &ThreadId,
    row: &MessageRow,
    imported_at: Timestamp,
) -> Result<[Event; 2], Error> {
    let created_at = time_or(
        Some(&row.created_at),
        time_or(Some(&row.updated_at), imported_at),
    );
    let updated_at = time_or(Some(&row.updated_at), created_at);
    let attachments = decoded_each("ChatAttachment", row.attachments_json.as_deref())?;
    let context = decoded(
        "OrchestrationMessageContext",
        row.context_json.as_deref().filter(|text| !text.is_empty()),
    )?;
    let user = row.role == "user";
    let item_id = item_id(&row.message_id);
    let with_context = |mut record: Value| {
        if let (Some(context), Some(record)) = (&context, record.as_object_mut()) {
            record.insert("context".to_owned(), context.clone());
        }
        record
    };
    let message: Message = serde_json::from_value(with_context(json!({
        "createdBy": if user { "user" } else { "agent" },
        "creationSource": "server",
        "id": row.message_id,
        "threadId": thread_id,
        "runId": null,
        "nodeId": null,
        "role": row.role,
        "text": row.text,
        "attachments": attachments,
        "streaming": false,
        "createdAt": created_at,
        "updatedAt": updated_at,
    })))?;
    let mut item = json!({
        "id": item_id,
        "threadId": thread_id,
        "runId": null,
        "nodeId": null,
        "providerThreadId": null,
        "providerTurnId": null,
        "nativeItemRef": null,
        "parentItemId": null,
        "ordinal": row.ordinal,
        "status": if row.is_streaming == 1 { "interrupted" } else { "completed" },
        "title": null,
        "startedAt": created_at,
        "completedAt": updated_at,
        "updatedAt": updated_at,
        "type": if user { "user_message" } else { "assistant_message" },
        "messageId": row.message_id,
        "text": row.text,
    });
    if let Some(item) = item.as_object_mut() {
        if user {
            item.insert("createdBy".to_owned(), json!("user"));
            item.insert("creationSource".to_owned(), json!("server"));
            item.insert("inputIntent".to_owned(), json!("turn_start"));
            item.insert("attachments".to_owned(), Value::Array(attachments));
        } else {
            item.insert("streaming".to_owned(), json!(false));
        }
    }
    let item: TurnItem = serde_json::from_value(with_context(item))?;
    Ok([
        event(
            format!("{PREFIX}:message:{}", row.message_id),
            thread_id,
            updated_at,
            EventBody::MessageUpdated(Box::new(message)),
        )?,
        event(
            item_id,
            thread_id,
            updated_at,
            EventBody::TurnItemUpdated(Box::new(item)),
        )?,
    ])
}
