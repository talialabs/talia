//! The `scheduled_tasks` table, with upstream's statements.

use serde::Serialize;
use serde_json::{Map, Value};
use talia_contracts_rpc::{ScheduledTask, ScheduledTaskThreadMode};
use talia_store::rusqlite::{self, Connection, Row, params};
use talia_store::{FromRow, Query};

use crate::error::{Failure, TaskError};

/// One row, as stored.
#[derive(Clone)]
pub(crate) struct TaskRow {
    pub task_id: String,
    title: String,
    prompt: String,
    enabled: i64,
    schedule_json: String,
    project_id: String,
    thread_id: Option<String>,
    thread_mode: String,
    send_mode: String,
    workspace_strategy_json: String,
    model_selection_json: String,
    runtime_mode: String,
    interaction_mode: String,
    created_by: String,
    creation_source: String,
    created_at: String,
    updated_at: String,
    next_run_at: Option<String>,
    pub last_run_at: Option<String>,
    pub last_run_status: String,
    last_run_error: Option<String>,
    last_run_queued: i64,
    run_count: i64,
    gate_script: Option<String>,
    webhook_token: Option<String>,
    webhook_secret: Option<String>,
    pub pending_outcome_message_id: Option<String>,
}

/// By its id alone: a row holds the webhook's token and secret.
impl std::fmt::Debug for TaskRow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TaskRow")
            .field("task_id", &self.task_id)
            .finish_non_exhaustive()
    }
}

impl FromRow for TaskRow {
    fn from_row(row: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            task_id: row.get("task_id")?,
            title: row.get("title")?,
            prompt: row.get("prompt")?,
            enabled: row.get("enabled")?,
            schedule_json: row.get("schedule_json")?,
            project_id: row.get("project_id")?,
            thread_id: row.get("thread_id")?,
            thread_mode: row.get("thread_mode")?,
            send_mode: row.get("send_mode")?,
            workspace_strategy_json: row.get("workspace_strategy_json")?,
            model_selection_json: row.get("model_selection_json")?,
            runtime_mode: row.get("runtime_mode")?,
            interaction_mode: row.get("interaction_mode")?,
            created_by: row.get("created_by")?,
            creation_source: row.get("creation_source")?,
            created_at: row.get("created_at")?,
            updated_at: row.get("updated_at")?,
            next_run_at: row.get("next_run_at")?,
            last_run_at: row.get("last_run_at")?,
            last_run_status: row.get("last_run_status")?,
            last_run_error: row.get("last_run_error")?,
            last_run_queued: row.get("last_run_queued")?,
            run_count: row.get("run_count")?,
            gate_script: row.get("gate_script")?,
            webhook_token: row.get("webhook_token")?,
            webhook_secret: row.get("webhook_secret")?,
            pending_outcome_message_id: row.get("pending_outcome_message_id")?,
        })
    }
}

impl TaskRow {
    /// The token of the webhook URL and the sender's signing secret.
    pub(crate) fn webhook_credentials(&self) -> (Option<&str>, Option<&str>) {
        (
            self.webhook_token.as_deref(),
            self.webhook_secret.as_deref(),
        )
    }

    /// The task as clients and the runner see it (`decodeRow`).
    pub(crate) fn task(&self) -> Result<ScheduledTask, TaskError> {
        self.decode().ok_or_else(|| {
            tracing::warn!(task_id = %self.task_id, "a scheduled task row does not decode");
            TaskError::of(&self.task_id, "Could not decode schedule task row.")
        })
    }

    fn decode(&self) -> Option<ScheduledTask> {
        let json = |text: &str| talia_json::parse(text).ok();
        let schedule = json(&self.schedule_json)?;
        let webhook = (schedule.get("type").and_then(Value::as_str) == Some("webhook"))
            .then(|| self.webhook())
            .flatten();
        let mut task = Map::new();
        let mut set = |key: &str, value: Value| task.insert(key.to_owned(), value);
        set("id", self.task_id.as_str().into());
        set("title", self.title.as_str().into());
        set("prompt", self.prompt.as_str().into());
        set("enabled", (self.enabled == 1).into());
        set("schedule", schedule);
        set("projectId", self.project_id.as_str().into());
        set("threadId", self.thread_id.clone().into());
        set("threadMode", self.thread_mode.as_str().into());
        set("sendMode", self.send_mode.as_str().into());
        set("workspaceStrategy", json(&self.workspace_strategy_json)?);
        set("modelSelection", json(&self.model_selection_json)?);
        set("runtimeMode", self.runtime_mode.as_str().into());
        set("interactionMode", self.interaction_mode.as_str().into());
        set("createdBy", self.created_by.as_str().into());
        set("creationSource", self.creation_source.as_str().into());
        set("createdAt", self.created_at.as_str().into());
        set("updatedAt", self.updated_at.as_str().into());
        set("nextRunAt", self.next_run_at.clone().into());
        set("lastRunAt", self.last_run_at.clone().into());
        set("lastRunStatus", self.last_run_status.as_str().into());
        set("lastRunError", self.last_run_error.clone().into());
        if self.last_run_queued == 1 {
            set("lastRunQueued", true.into());
        }
        if self.pending_outcome_message_id.is_some() {
            set("lastRunInProgress", true.into());
        }
        set("runCount", self.run_count.into());
        if let Some(script) = &self.gate_script {
            set("gateScript", script.as_str().into());
        }
        if let Some(webhook) = webhook {
            set("webhook", webhook);
        }
        let decoded = talia_schema::schema("ScheduledTask")?
            .decode(&task.into())
            .ok()?;
        serde_json::from_value(decoded).ok()
    }

    /// The path of a webhook task on this server; `Schedules::put_urls` adds the
    /// lasting address.
    fn webhook(&self) -> Option<Value> {
        let token = self.webhook_token.as_ref()?;
        let id = talia_prims::js::encode_uri_component(&self.task_id).ok()?;
        let mut webhook = Map::new();
        webhook.insert("path".into(), format!("{HOOKS}/{id}/{token}").into());
        webhook.insert("url".into(), Value::Null);
        webhook.insert("hasSecret".into(), self.webhook_secret.is_some().into());
        Some(webhook.into())
    }
}

/// Where this server takes webhooks.
pub(crate) const HOOKS: &str = "/api/hooks";

/// Every row, newest first.
pub(crate) fn all(conn: &Connection) -> talia_store::Result<Vec<TaskRow>> {
    conn.all(
        "SELECT * FROM scheduled_tasks ORDER BY created_at DESC, task_id ASC",
        [],
    )
}

pub(crate) fn get(conn: &Connection, task_id: &str) -> talia_store::Result<Option<TaskRow>> {
    conn.first("SELECT * FROM scheduled_tasks WHERE task_id = ?", [task_id])
}

/// The decoded task, when there is such a row.
pub(crate) fn find(conn: &Connection, task_id: &str) -> Result<Option<ScheduledTask>, Failure> {
    Ok(get(conn, task_id)?.map(|row| row.task()).transpose()?)
}

/// `JSON.stringify` of a part of a task.
pub(crate) fn json<T: Serialize>(value: &T) -> Result<String, TaskError> {
    talia_json::to_string(value).map_err(|error| {
        tracing::warn!(%error, "a scheduled task does not serialize");
        TaskError::new("Could not save schedule task.")
    })
}

/// A literal such as `"continue"` as the column holds it.
pub(crate) fn word<T: Serialize>(value: &T) -> Result<String, TaskError> {
    match serde_json::to_value(value) {
        Ok(Value::String(word)) => Ok(word),
        _ => Err(TaskError::new("Could not save schedule task.")),
    }
}

/// A count as the column holds it.
pub(crate) fn count(value: u64) -> i64 {
    i64::try_from(value).unwrap_or(i64::MAX)
}

/// `scheduledTaskThreadMode`: the stored mode, or what the binding implies.
pub(crate) fn thread_mode(task: &ScheduledTask) -> ScheduledTaskThreadMode {
    task.thread_mode.flatten().unwrap_or({
        if task.thread_id.is_some() {
            ScheduledTaskThreadMode::Continue
        } else {
            ScheduledTaskThreadMode::NewThread
        }
    })
}

/// What a save keeps of the row it replaces.
pub(crate) struct Kept<'a> {
    /// The send mode of the request; the stored one stays when it has none.
    pub send_mode: Option<String>,
    /// The schedule this save read, when it leaves the schedule as it is.
    pub schedule_json: Option<String>,
    /// The thread this save unbinds; any other stored thread is kept.
    pub unbound_thread: Option<&'a str>,
    pub webhook: Webhook,
}

/// What a save writes of the webhook URL; nothing for another trigger.
#[derive(Default)]
pub(crate) struct Webhook {
    /// Kept only for a task that had none: rotating is what changes a token.
    pub token: Option<String>,
    pub secret: Option<String>,
    /// Without it the stored secret stays.
    pub secret_changed: bool,
    /// What the row was read to hold, for a save that finds it gone by then: a
    /// token nobody has had, and whether the secret above was the row's.
    pub fresh_token: Option<String>,
    pub kept_secret: bool,
}

/// Inserts or updates the task (`saveTask`). Run transitions own the columns
/// of a run, which a save must not overwrite. `false` when the task was to be
/// updated and is gone.
pub(crate) fn save(
    conn: &Connection,
    task: &ScheduledTask,
    require_existing: bool,
    kept: &Kept<'_>,
) -> Result<bool, Failure> {
    let saved: Option<Written> = conn.first(
        "INSERT INTO scheduled_tasks (
           task_id, title, prompt, enabled, schedule_json, project_id, thread_id, thread_mode,
           send_mode, workspace_strategy_json, model_selection_json, runtime_mode,
           interaction_mode, created_by, creation_source, created_at, updated_at, next_run_at,
           last_run_at, last_run_status, last_run_error, run_count, gate_script, webhook_token,
           webhook_secret
         )
         SELECT ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18,
                ?19, ?20, ?21, ?22, ?23, ?28, ?29
         WHERE ?24 = 1 OR EXISTS (SELECT 1 FROM scheduled_tasks WHERE task_id = ?1)
         ON CONFLICT (task_id)
         DO UPDATE SET
           title = excluded.title,
           prompt = excluded.prompt,
           enabled = excluded.enabled,
           schedule_json = excluded.schedule_json,
           project_id = excluded.project_id,
           -- A first run may bind the thread while this save is in flight, so a save
           -- without a thread keeps any thread but the one it unbinds.
           thread_id = CASE
             WHEN excluded.thread_mode = 'new_thread' THEN NULL
             WHEN excluded.project_id != scheduled_tasks.project_id THEN excluded.thread_id
             ELSE COALESCE(excluded.thread_id, NULLIF(scheduled_tasks.thread_id, ?25))
           END,
           thread_mode = excluded.thread_mode,
           send_mode = COALESCE(?26, scheduled_tasks.send_mode),
           workspace_strategy_json = excluded.workspace_strategy_json,
           model_selection_json = excluded.model_selection_json,
           runtime_mode = excluded.runtime_mode,
           interaction_mode = excluded.interaction_mode,
           gate_script = excluded.gate_script,
           updated_at = excluded.updated_at,
           -- Keep a next_run_at that a finishing run moved during this save, unless
           -- another edit changed the schedule or enabled state meanwhile.
           next_run_at = CASE
             WHEN ?27 IS NOT NULL
               AND scheduled_tasks.schedule_json IN (excluded.schedule_json, ?27)
               AND scheduled_tasks.enabled = excluded.enabled
             THEN scheduled_tasks.next_run_at
             ELSE excluded.next_run_at
           END,
           -- Only rotating changes a live token, so a save that races one cannot
           -- bring the old URL back.
           webhook_token = CASE
             WHEN excluded.webhook_token IS NULL THEN NULL
             ELSE COALESCE(scheduled_tasks.webhook_token, excluded.webhook_token)
           END,
           webhook_secret = CASE
             WHEN ?30 = 1 THEN excluded.webhook_secret
             ELSE scheduled_tasks.webhook_secret
           END
         RETURNING task_id",
        params![
            task.id.as_str(),
            task.title.as_str(),
            task.prompt.as_str(),
            i64::from(task.enabled),
            json(&task.schedule)?,
            task.project_id.as_str(),
            task.thread_id.as_ref().map(|id| id.as_str()),
            word(&thread_mode(task))?,
            word(&task.send_mode)?,
            json(&task.workspace_strategy)?,
            json(&task.model_selection)?,
            word(&task.runtime_mode)?,
            word(&task.interaction_mode)?,
            word(&task.created_by)?,
            word(&task.creation_source)?,
            task.created_at,
            task.updated_at,
            task.next_run_at,
            task.last_run_at,
            word(&task.last_run_status)?,
            task.last_run_error,
            count(task.run_count),
            task.gate_script
                .as_ref()
                .and_then(Option::as_ref)
                .map(|script| script.as_str()),
            i64::from(!require_existing),
            kept.unbound_thread,
            kept.send_mode,
            kept.schedule_json,
            kept.webhook.token,
            kept.webhook.secret,
            i64::from(kept.webhook.secret_changed),
        ],
    )?;
    Ok(saved.is_some())
}

/// That a statement wrote the row its `RETURNING` names.
pub(crate) struct Written;

impl FromRow for Written {
    fn from_row(_: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self)
    }
}

/// The one column of a row of one.
pub(crate) struct Text(pub String);

impl FromRow for Text {
    fn from_row(row: &Row<'_>) -> rusqlite::Result<Self> {
        row.get(0).map(Self)
    }
}

/// Removes a task and what was recorded of its webhook.
pub(crate) fn delete(conn: &Connection, task_id: &str) -> talia_store::Result<()> {
    conn.run(
        "DELETE FROM scheduled_task_webhook_deliveries WHERE task_id = ?",
        [task_id],
    )?;
    conn.run("DELETE FROM scheduled_tasks WHERE task_id = ?", [task_id])?;
    Ok(())
}

/// Gives the tasks of these threads to a project, and says how many moved.
pub(crate) fn move_to_project(
    conn: &Connection,
    thread_ids: &[&str],
    project_id: &str,
) -> talia_store::Result<usize> {
    let mut moved = 0;
    for thread_id in thread_ids {
        moved += conn.run(
            "UPDATE scheduled_tasks SET project_id = ?1
             WHERE project_id != ?1 AND thread_id = ?2",
            [project_id, *thread_id],
        )?;
    }
    Ok(moved)
}

/// Removes the tasks bound to a thread, and says how many there were.
/// The ids of the tasks it removed.
pub(crate) fn delete_for_thread(
    conn: &Connection,
    thread_id: &str,
) -> talia_store::Result<Vec<String>> {
    conn.run(
        "DELETE FROM scheduled_task_webhook_deliveries
         WHERE task_id IN (SELECT task_id FROM scheduled_tasks WHERE thread_id = ?)",
        [thread_id],
    )?;
    let removed: Vec<Text> = conn.all(
        "DELETE FROM scheduled_tasks WHERE thread_id = ? RETURNING task_id",
        [thread_id],
    )?;
    Ok(removed.into_iter().map(|id| id.0).collect())
}
