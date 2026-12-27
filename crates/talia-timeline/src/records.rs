//! One thread's records, whole or as a window needs them
//! (`readCanonicalProjection`, `ProjectionStore.ts:5373`).

use std::collections::{HashMap, HashSet};

use serde::de::DeserializeOwned;
use serde::de::value::StrDeserializer;
use serde_json::json;
use talia_contracts::{
    OrchestrationV2PendingBackgroundTask as BackgroundTask, OrchestrationV2RunStatus as RunStatus,
};
use talia_model::{Message, ProviderThread, RecordField, Thread, ThreadId, TurnItem, TurnItemId};
use talia_store::Json;
use talia_store::rusqlite::types::Value;
use talia_store::rusqlite::{Connection, OptionalExtension};

use crate::error::{Error, Result};
use crate::fold;
use crate::history::DELETED_STEPS;
use crate::item::{self, Item};
use crate::projection::{Projection, VisibleItem};
use crate::rows::{id, id_list, named, named_all, named_items};
use crate::window::{self, Window};

/// A thread's live nodes are only read through their own index.
const LIVE_NODES: &str = "INDEXED BY orchestration_v2_projection_nodes_live_idx";

/// A todo list is never closed when its run ends, so an old run's list is not
/// live work.
fn todo_list_of_settled_run(row: &str) -> String {
    format!(
        "({row}.kind = 'todo_list' AND {row}.run_id IS NOT NULL AND NOT EXISTS (
          SELECT 1 FROM orchestration_v2_projection_runs AS todo_run
            INDEXED BY orchestration_v2_projection_runs_run_status_idx
          WHERE todo_run.run_id = {row}.run_id
            AND todo_run.status IN ('queued','preparing','starting','running','waiting')
        ))"
    )
}

/// Threads a run started by a person presents as its own idle compaction.
const IDLE_COMPACTION_TEXT: &str = "/compact";

/// `isSilentShellRun`: a compaction the server ran by itself.
fn is_silent_shell_run(alias: &str) -> String {
    let text = "trim(json_extract(prompt.payload_json, '$.text'),
        char(9, 10, 11, 12, 13, 32, 160, 5760, 8192, 8193, 8194, 8195,
          8196, 8197, 8198, 8199, 8200, 8201, 8202, 8232, 8233, 8239, 8287, 12288, 65279))";
    format!(
        "({alias}.status <> 'failed'
        AND EXISTS (
          SELECT 1 FROM orchestration_v2_projection_messages prompt
          WHERE prompt.message_id = json_extract({alias}.payload_json, '$.userMessageId')
            AND (
              prompt.role = 'user'
              AND lower({text}) = '{IDLE_COMPACTION_TEXT}'
              AND coalesce(json_array_length(prompt.payload_json, '$.attachments'), 0) = 0
              AND (
                json_extract(prompt.payload_json, '$.idleCompaction') IS NOT NULL
                OR (
                  json_extract(prompt.payload_json, '$.createdBy') = 'agent'
                  AND json_extract(prompt.payload_json, '$.creationSource') = 'server'
                )
              )
            )
        ) AND NOT EXISTS (
          SELECT 1 FROM orchestration_v2_projection_turn_items compaction
          WHERE compaction.thread_id = {alias}.thread_id AND compaction.run_id = {alias}.run_id
            AND compaction.type = 'compaction'
            AND compaction.status = 'failed'
        ))"
    )
}

/// The newest run not held or outlived before it started, which the sidebar
/// presents (`latestUnheldRun`).
fn presented_shell_run_id() -> String {
    let earlier = is_silent_shell_run("earlier");
    let candidate = is_silent_shell_run("candidate");
    format!(
        "(SELECT candidate.run_id
          FROM orchestration_v2_projection_runs candidate
          WHERE candidate.thread_id = :thread
            AND NOT (
              candidate.status = 'queued'
              AND json_extract(candidate.payload_json, '$.queueHeld') IS 1
            )
            AND NOT (
              candidate.status = 'cancelled'
              AND json_extract(candidate.payload_json, '$.startedAt') IS NULL
              AND candidate.completed_at IS NOT NULL
              -- A scalar subquery keeps ORDER BY, so the walk starts at the
              -- nearest earlier run.
              AND (
                SELECT 1 FROM orchestration_v2_projection_runs earlier
                WHERE earlier.thread_id = candidate.thread_id
                  AND earlier.ordinal < candidate.ordinal
                  AND earlier.status <> 'queued'
                  AND NOT {earlier}
                  AND (
                    earlier.completed_at IS NULL
                    OR julianday(earlier.completed_at) >= julianday(candidate.completed_at)
                  )
                ORDER BY earlier.ordinal DESC
                LIMIT 1
              ) IS NOT NULL
            )
            AND NOT {candidate}
          ORDER BY candidate.ordinal DESC, candidate.run_id DESC
          LIMIT 1)"
    )
}

/// The todo list a window keeps, however old: a newer completion must not let
/// an older active one come back after paging.
struct LatestTodoList {
    plan_id: Option<String>,
    run_id: Option<String>,
    provider_thread_id: Option<String>,
    last_plan_id: Option<String>,
}

fn latest_todo_list(conn: &Connection, thread_id: &ThreadId) -> Result<Option<LatestTodoList>> {
    let sql = "
        WITH latest_owner AS MATERIALIZED (
          SELECT plan.plan_id, owner.run_id, owner.provider_thread_id
          FROM orchestration_v2_projection_plans AS plan
          INNER JOIN orchestration_v2_projection_runs AS owner
            ON owner.thread_id = plan.thread_id AND owner.run_id = plan.run_id
          WHERE plan.thread_id = ?1
            AND plan.kind = 'todo_list' AND plan.status <> 'superseded'
          ORDER BY owner.ordinal DESC, plan.plan_id DESC
          LIMIT 1
        )
        SELECT COALESCE(CASE WHEN EXISTS (
          SELECT 1 FROM orchestration_v2_projection_plans
          WHERE thread_id = ?1 AND run_id = owner.run_id
            AND kind = 'todo_list' AND status <> 'superseded'
            AND plan_id <> owner.plan_id
        ) THEN (
          -- Plan UUIDs cannot order replacements within a run.
          SELECT plan.plan_id
          FROM orchestration_v2_projection_turn_items AS item
          CROSS JOIN orchestration_v2_projection_plans AS plan
            ON plan.plan_id = json_extract(item.payload_json, '$.planId')
          WHERE item.run_id = owner.run_id AND item.thread_id = ?1
            AND item.type = 'todo_list'
            AND plan.run_id = owner.run_id AND plan.thread_id = ?1
            AND plan.kind = 'todo_list' AND plan.status <> 'superseded'
          ORDER BY item.ordinal DESC
          LIMIT 1
        ) END, owner.plan_id) AS plan_id, owner.run_id, owner.provider_thread_id,
        (
          SELECT MAX(plan_id) FROM orchestration_v2_projection_plans
          WHERE thread_id = ?1 AND run_id = owner.run_id
        ) AS last_plan_id
        FROM latest_owner AS owner";
    Ok(conn
        .prepare_cached(sql)?
        .query_row([thread_id.as_str()], |row| {
            Ok(LatestTodoList {
                plan_id: row.get(0)?,
                run_id: row.get(1)?,
                provider_thread_id: row.get(2)?,
                last_plan_id: row.get(3)?,
            })
        })
        .optional()?)
}

/// The thread's own record, deleted or not.
pub fn thread(conn: &Connection, thread_id: &ThreadId) -> Result<Thread> {
    named_all(
        conn,
        "SELECT payload_json FROM orchestration_v2_projection_threads
         WHERE thread_id = :thread LIMIT 1",
        &[(":thread", Value::Text(thread_id.as_str().to_owned()))],
    )?
    .into_iter()
    .next()
    .ok_or_else(|| Error::NotFound(thread_id.clone()))
}

fn optional(value: Option<&str>) -> Value {
    value.map_or(Value::Null, |text| Value::Text(text.to_owned()))
}

/// Every record of the thread, with the items of its whole history.
pub fn all(conn: &Connection, thread_id: &ThreadId) -> Result<Projection> {
    selected(conn, thread_id, |_| true)
}

/// What a history page is chosen from. Of a fork's source every run says what
/// is inherited; of the thread itself only those that hide rows are asked, and
/// of its attempts the superseded ones.
pub fn history_index(conn: &Connection, thread_id: &ThreadId, source: bool) -> Result<Projection> {
    let mut projection = selected(conn, thread_id, |field| {
        source && matches!(field, RecordField::Runs | RecordField::Attempts)
    })?;
    if !source {
        let params = [(":thread", Value::Text(thread_id.as_str().to_owned()))];
        projection.runs = named_all(
            conn,
            "SELECT payload_json FROM orchestration_v2_projection_runs
             WHERE thread_id = :thread AND status IN ('rolled_back', 'queued', 'cancelled')",
            &params,
        )?;
        projection.attempts = named_all(
            conn,
            "SELECT payload_json FROM orchestration_v2_projection_run_attempts
             WHERE thread_id = :thread AND status = 'superseded'
             ORDER BY run_id ASC, attempt_ordinal ASC",
            &params,
        )?;
    }
    projection.turn_items = item_index(conn, thread_id)?;
    Ok(projection)
}

/// One record of each kind that [`item_index`] stands a row in with.
struct StandIns {
    user: TurnItem,
    assistant: TurnItem,
    /// What a conversation leaves out.
    work: TurnItem,
    /// Not a message, and yet a conversation may begin with it.
    plan: TurnItem,
    /// What else it shows.
    other: TurnItem,
}

impl StandIns {
    fn new(thread_id: &ThreadId) -> Result<Self> {
        let of = |kind: &str, fields: serde_json::Value| -> Result<TurnItem> {
            let mut item = json!({
                "type": kind, "id": "-", "threadId": thread_id, "runId": null, "nodeId": null,
                "providerThreadId": null, "providerTurnId": null, "nativeItemRef": null,
                "parentItemId": null, "ordinal": 0, "status": "completed", "title": null,
                "startedAt": null, "completedAt": null, "updatedAt": "1970-01-01T00:00:00.000Z",
            });
            if let (Some(item), serde_json::Value::Object(fields)) = (item.as_object_mut(), fields)
            {
                item.extend(fields);
            }
            Ok(serde_json::from_value(item)?)
        };
        Ok(Self {
            user: of(
                "user_message",
                json!({"createdBy": "user", "creationSource": "web", "messageId": "-",
                       "inputIntent": "turn_start", "text": "", "attachments": []}),
            )?,
            assistant: of(
                "assistant_message",
                json!({"messageId": "-", "text": "", "streaming": false}),
            )?,
            work: of("command_execution", json!({"input": ""}))?,
            plan: of(
                "proposed_plan",
                json!({"planId": "-", "markdown": "", "streaming": false}),
            )?,
            other: of("web_search", json!({}))?,
        })
    }
}

/// A column's text as one of the words a field takes.
pub(crate) fn word<T: DeserializeOwned>(text: &str) -> Result<T> {
    Ok(T::deserialize(StrDeserializer::<serde_json::Error>::new(
        text,
    ))?)
}

/// The thread's items as a history page chooses among them, from their columns.
/// Each stands in for a row with what a choice asks and no more (a message,
/// work or something else, its run, its place), and is read with [`hydrate`]
/// once a page has it. The few kinds a choice asks more of are read in full.
/// SQLite then fetches neither what commands printed nor the other large items,
/// most of a long thread's bytes, and they are not decoded.
///
/// Every row satisfies `inline_work_output >= 0` (it is 0 or 1); saying so lets
/// the index of upstream's migration 139 hold every column asked here.
pub fn item_index(conn: &Connection, thread_id: &ThreadId) -> Result<Vec<Item>> {
    item_index_of(conn, thread_id, 0..i64::MAX, None)
}

/// [`item_index`] of the items with these ordinals, all of them or those of
/// the runs listed in `runs`, a JSON array of their ids.
pub fn item_index_of(
    conn: &Connection,
    thread_id: &ThreadId,
    ordinals: std::ops::Range<i64>,
    runs: Option<&str>,
) -> Result<Vec<Item>> {
    let stand_ins = StandIns::new(thread_id)?;
    let of_runs = match runs {
        Some(_) => "AND run_id IN (SELECT value FROM json_each(?4))",
        None => "AND ?4 IS NULL",
    };
    let mut statement = conn.prepare_cached(&format!(
        "SELECT turn_item_id, run_id, node_id, ordinal, type, status,
           CASE
             WHEN type IN ('user_message', 'assistant_message')
               THEN json_extract(payload_json, '$.messageId', '$.createdBy', '$.inputIntent')
             WHEN type IN
               ('notification', 'run_interrupt_request', 'run_interrupt_result', 'fork')
               THEN payload_json
           END
         FROM orchestration_v2_projection_turn_items
           INDEXED BY orchestration_v2_projection_turn_items_window_ordinal_idx
         WHERE thread_id = ?1 AND inline_work_output >= 0
           AND ordinal >= ?2 AND ordinal < ?3 {of_runs}
         ORDER BY ordinal ASC, turn_item_id ASC"
    ))?;
    let mut rows = statement.query((thread_id.as_str(), ordinals.start, ordinals.end, runs))?;
    let mut items = Vec::new();
    while let Some(row) = rows.next()? {
        let kind: String = row.get(4)?;
        let mut stand_in = match kind.as_str() {
            "notification" | "run_interrupt_request" | "run_interrupt_result" | "fork" => {
                let Json(full) = row.get::<_, Json<TurnItem>>(6)?;
                items.push(Item::new(full));
                continue;
            }
            "user_message" => stand_ins.user.clone(),
            "assistant_message" => stand_ins.assistant.clone(),
            "command_execution" | "reasoning" | "file_change" | "dynamic_tool" => {
                stand_ins.work.clone()
            }
            "proposed_plan" => stand_ins.plan.clone(),
            _ => stand_ins.other.clone(),
        };
        let run: Option<String> = row.get(1)?;
        let node: Option<String> = row.get(2)?;
        item::place(
            &mut stand_in,
            id(row.get(0)?)?,
            run.map(id).transpose()?,
            node.map(id).transpose()?,
            u64::try_from(row.get::<_, i64>(3)?).map_err(crate::error::invalid)?,
            word(&row.get::<_, String>(5)?)?,
        );
        if let TurnItem::UserMessage(_) | TurnItem::AssistantMessage(_) = stand_in {
            let fields: String = row.get(6)?;
            let (message, created_by, intent): (String, Option<String>, Option<String>) =
                serde_json::from_str(&fields)?;
            match &mut stand_in {
                TurnItem::UserMessage(user) => {
                    user.message_id = id(message)?;
                    user.created_by = word(created_by.as_deref().unwrap_or_default())?;
                    user.input_intent = word(intent.as_deref().unwrap_or_default())?;
                }
                TurnItem::AssistantMessage(assistant) => assistant.message_id = id(message)?,
                _ => {}
            }
        }
        items.push(Item::new(stand_in));
    }
    Ok(items)
}

/// Reads in full the rows that [`item_index`] stood in for, as
/// [`crate::read::history_projection`] gives them.
pub fn hydrate(conn: &Connection, rows: &mut [VisibleItem]) -> Result<()> {
    let ids = id_list(rows.iter().map(|row| item::id(&row.item).as_str()));
    let full: HashMap<TurnItemId, Item> = named_items(
        conn,
        "SELECT payload_json FROM orchestration_v2_projection_turn_items
         WHERE turn_item_id IN (SELECT value FROM json_each(:ids))",
        &[(":ids", Value::Text(ids))],
    )?
    .into_iter()
    .map(|item| (item::id(&item).clone(), item))
    .collect();
    // A fork's marker is not stored.
    for row in rows {
        if let Some(item) = full.get(item::id(&row.item)) {
            row.item = item.clone();
        }
    }
    Ok(())
}

/// The thread's record and the lists `wanted` names, the others empty.
/// Messages are put in the order of the items only where those are wanted too.
pub fn selected(
    conn: &Connection,
    thread_id: &ThreadId,
    wanted: impl Fn(RecordField) -> bool,
) -> Result<Projection> {
    let thread = thread(conn, thread_id)?;
    let mut projection = Projection::of(thread);
    let params = [(":thread", Value::Text(thread_id.as_str().to_owned()))];
    let p = &params[..];
    if wanted(RecordField::TurnItems) {
        projection.turn_items = named_items(
            conn,
            "SELECT payload_json FROM orchestration_v2_projection_turn_items
             WHERE thread_id = :thread ORDER BY ordinal ASC, turn_item_id ASC",
            p,
        )?;
    }
    if wanted(RecordField::Runs) {
        projection.runs = named_all(
            conn,
            "SELECT payload_json FROM orchestration_v2_projection_runs
             WHERE thread_id = :thread ORDER BY ordinal ASC",
            p,
        )?;
    }
    if wanted(RecordField::Attempts) {
        projection.attempts = named_all(
            conn,
            "SELECT payload_json FROM orchestration_v2_projection_run_attempts
             WHERE thread_id = :thread ORDER BY run_id ASC, attempt_ordinal ASC",
            p,
        )?;
    }
    if wanted(RecordField::Nodes) {
        projection.nodes = named_all(
            conn,
            "SELECT payload_json FROM orchestration_v2_projection_nodes AS node
             WHERE node.thread_id = :thread
             ORDER BY COALESCE(node.started_at, ''), node.node_id ASC",
            p,
        )?;
    }
    if wanted(RecordField::Subagents) {
        projection.subagents = named_all(
            conn,
            "SELECT payload_json FROM orchestration_v2_projection_subagents AS subagent
             WHERE thread_id = :thread
             ORDER BY COALESCE(started_at, ''), subagent_id ASC",
            p,
        )?;
    }
    if wanted(RecordField::ProviderSessions) {
        projection.provider_sessions = named_all(
            conn,
            "SELECT sessions.payload_json
             FROM orchestration_v2_projection_provider_sessions AS sessions
             INNER JOIN orchestration_v2_projection_provider_session_bindings AS bindings
               ON bindings.provider_session_id = sessions.provider_session_id
             WHERE bindings.thread_id = :thread
             ORDER BY sessions.updated_at ASC, sessions.provider_session_id ASC",
            p,
        )?;
    }
    if wanted(RecordField::ProviderThreads) {
        projection.provider_threads = named_all(
            conn,
            "SELECT payload_json FROM orchestration_v2_projection_provider_threads
             WHERE (thread_id = :thread
               OR owner_node_id IN (
                 SELECT owner.node_id
                 FROM orchestration_v2_projection_provider_threads AS owned
                   INDEXED BY orchestration_v2_projection_provider_threads_owner_idx
                 CROSS JOIN orchestration_v2_projection_nodes AS owner
                   ON owner.node_id = owned.owner_node_id
                 WHERE owned.owner_node_id IS NOT NULL AND owner.thread_id = :thread)
               OR provider_thread_id IN (
                 SELECT provider_thread_id
                 FROM orchestration_v2_projection_subagents
                 WHERE thread_id = :thread
                   AND provider_thread_id IS NOT NULL))
             ORDER BY COALESCE(first_run_ordinal, 0), provider_thread_id ASC",
            p,
        )?;
    }
    if wanted(RecordField::ProviderTurns) {
        projection.provider_turns = named_all(
            conn,
            "SELECT payload_json FROM orchestration_v2_projection_provider_turns
             WHERE thread_id = :thread ORDER BY provider_thread_id ASC, ordinal ASC",
            p,
        )?;
    }
    if wanted(RecordField::RuntimeRequests) {
        projection.runtime_requests = named_all(
            conn,
            "SELECT payload_json FROM orchestration_v2_projection_runtime_requests
             WHERE thread_id = :thread ORDER BY created_at ASC, runtime_request_id ASC",
            p,
        )?;
    }
    if wanted(RecordField::Messages) {
        let messages: Vec<Message> = named_all(
            conn,
            "SELECT payload_json FROM orchestration_v2_projection_messages
             WHERE thread_id = :thread ORDER BY created_at ASC, message_id ASC",
            p,
        )?;
        projection.messages = sort_messages(messages, &projection.turn_items);
    }
    if wanted(RecordField::Plans) {
        projection.plans = named_all(
            conn,
            "SELECT payload_json FROM orchestration_v2_projection_plans
             WHERE thread_id = :thread ORDER BY plan_id ASC",
            p,
        )?;
    }
    if wanted(RecordField::CheckpointScopes) {
        projection.checkpoint_scopes = named_all(
            conn,
            "SELECT payload_json FROM orchestration_v2_projection_checkpoint_scopes
             WHERE thread_id = :thread ORDER BY ordinal_within_parent ASC, scope_id ASC",
            p,
        )?;
    }
    if wanted(RecordField::Checkpoints) {
        projection.checkpoints = named_all(
            conn,
            "SELECT payload_json FROM orchestration_v2_projection_checkpoints
             WHERE thread_id = :thread ORDER BY scope_id ASC, ordinal_within_scope ASC",
            p,
        )?;
    }
    if wanted(RecordField::ContextHandoffs) {
        projection.context_handoffs = named_all(
            conn,
            "SELECT payload_json FROM orchestration_v2_projection_context_handoffs
             WHERE thread_id = :thread ORDER BY rowid ASC",
            p,
        )?;
    }
    if wanted(RecordField::ContextTransfers) {
        projection.context_transfers = named_all(
            conn,
            "SELECT payload_json FROM orchestration_v2_projection_context_transfers
             WHERE (source_thread_id = :thread OR target_thread_id = :thread)
             ORDER BY rowid ASC",
            p,
        )?;
    }
    Ok(projection)
}

/// The turn items of a window.
pub fn window_items(conn: &Connection, thread_id: &ThreadId, window: &Window) -> Result<Vec<Item>> {
    let rows = window::retained_rows(conn, thread_id, window)?;
    if let Some(turns) = &rows.folds {
        return fold::window::items(conn, thread_id, &rows, turns);
    }
    named_items(
        conn,
        &format!("{}{}", rows.cte, window::RETAINED_ITEMS),
        &rows.params,
    )
}

/// The distinct values of one id over the items, as `json_each` takes them.
fn cohort<'a>(items: &'a [Item], field: impl Fn(&'a TurnItem) -> Option<&'a str>) -> String {
    let mut seen = HashSet::new();
    id_list(
        items
            .iter()
            .filter_map(|item| field(item))
            .filter(|id| seen.insert(*id)),
    )
}

fn plan_id(item: &TurnItem) -> Option<&str> {
    match item {
        TurnItem::ProposedPlan(item) => Some(item.plan_id.as_str()),
        TurnItem::TodoList(item) => Some(item.plan_id.as_str()),
        _ => None,
    }
}

fn checkpoint_id(item: &TurnItem) -> Option<&str> {
    match item {
        TurnItem::Checkpoint(item) => Some(item.checkpoint_id.as_str()),
        _ => None,
    }
}

fn handoff_id(item: &TurnItem) -> Option<&str> {
    match item {
        TurnItem::Handoff(item) => Some(item.context_handoff_id.as_str()),
        _ => None,
    }
}

/// What a fork reads of its source: the runs, their attempts and the items.
pub fn window_source(
    conn: &Connection,
    thread_id: &ThreadId,
    window: &Window,
) -> Result<Projection> {
    let mut projection = Projection::of(thread(conn, thread_id)?);
    projection.turn_items = window_items(conn, thread_id, window)?;
    let cohort_runs = cohort(&projection.turn_items, |item| {
        item::run_id(item).map(|id| id.as_str())
    });
    let todo = latest_todo_list(conn, thread_id)?;
    let params = window_params(thread_id, window, &cohort_runs, todo.as_ref());
    projection.runs = window_runs(conn, window, todo.as_ref(), &params)?;
    projection.attempts = named_all(conn, WINDOW_ATTEMPTS, &params)?;
    Ok(projection)
}

fn window_params(
    thread_id: &ThreadId,
    window: &Window,
    cohort_runs: &str,
    todo: Option<&LatestTodoList>,
) -> Vec<(&'static str, Value)> {
    vec![
        (":thread", Value::Text(thread_id.as_str().to_owned())),
        (":runs", Value::Text(cohort_runs.to_owned())),
        (
            ":required_run",
            optional(window.required_run_id.as_ref().map(|id| id.as_str())),
        ),
        (
            ":todo_run",
            optional(todo.and_then(|todo| todo.run_id.as_deref())),
        ),
        (
            ":todo_plan",
            optional(todo.and_then(|todo| todo.plan_id.as_deref())),
        ),
        (
            ":todo_last_plan",
            optional(todo.and_then(|todo| todo.last_plan_id.as_deref())),
        ),
        (
            ":todo_thread",
            optional(todo.and_then(|todo| todo.provider_thread_id.as_deref())),
        ),
    ]
}

fn window_runs(
    conn: &Connection,
    window: &Window,
    todo: Option<&LatestTodoList>,
    params: &[(&str, Value)],
) -> Result<Vec<talia_model::Run>> {
    let mut branches = vec![
        "SELECT rowid FROM orchestration_v2_projection_runs
           INDEXED BY orchestration_v2_projection_runs_thread_status_idx
         WHERE thread_id = :thread
           AND status IN ('queued','preparing','starting','running','waiting')"
            .to_owned(),
        "SELECT rowid FROM orchestration_v2_projection_runs
         WHERE run_id IN (SELECT value FROM json_each(:runs)) AND +thread_id = :thread"
            .to_owned(),
    ];
    let one_run = |id: &str| {
        format!(
            "SELECT rowid FROM orchestration_v2_projection_runs
             WHERE run_id = {id} AND +thread_id = :thread"
        )
    };
    if window.required_run_id.is_some() {
        branches.push(one_run(":required_run"));
    }
    // The sidebar's latest run stays, even when its items are older.
    if window.anchor_item_id.is_none() && window.required_run_id.is_none() {
        branches.push(one_run(&presented_shell_run_id()));
    }
    if todo.is_some_and(|todo| todo.run_id.is_some()) {
        branches.push(one_run(":todo_run"));
    }
    // Queued or cancelled turns must not hide the latest actual session.
    if todo.is_some_and(|todo| todo.plan_id.is_some()) {
        branches.push(
            "SELECT rowid FROM (
               SELECT rowid FROM orchestration_v2_projection_runs
               WHERE thread_id = :thread
                 AND provider_thread_id IS NOT NULL
                 AND json_extract(payload_json, '$.startedAt') IS NOT NULL
               ORDER BY ordinal DESC
               LIMIT 1
             )"
            .to_owned(),
        );
    }
    named_all(
        conn,
        &format!(
            "SELECT payload_json FROM orchestration_v2_projection_runs
             WHERE rowid IN ({})
             ORDER BY ordinal ASC",
            branches.join("\nUNION ALL\n")
        ),
        params,
    )
}

/// Each branch seeks; one `OR` would read every attempt the thread ever made.
const WINDOW_ATTEMPTS: &str = "
    SELECT payload_json FROM orchestration_v2_projection_run_attempts
    WHERE rowid IN (
      SELECT rowid FROM orchestration_v2_projection_run_attempts
        INDEXED BY orchestration_v2_projection_run_attempts_live_idx
      WHERE thread_id = :thread AND status IN ('pending','starting','running','waiting')
      UNION ALL
      SELECT rowid FROM orchestration_v2_projection_run_attempts
        INDEXED BY orchestration_v2_projection_run_attempts_thread_idx
      WHERE thread_id = :thread
        AND run_id IN (SELECT value FROM json_each(:runs))
    )
    ORDER BY run_id ASC, attempt_ordinal ASC";

/// The nodes a window needs: those of its items, the live ones and their
/// parents, ordered as the node read returns them.
fn window_node_ids(
    conn: &Connection,
    window: &Window,
    cohort_nodes: &str,
    params: &[(&str, Value)],
) -> Result<Vec<String>> {
    let live = todo_list_of_settled_run("live");
    let required = |select: &str, table: &str| {
        if window.required_run_id.is_none() {
            String::new()
        } else {
            format!("UNION SELECT {select} FROM {table} AND run_id = :required_run")
        }
    };
    let required_attempts = required(
        "root_node_id",
        "orchestration_v2_projection_run_attempts
           INDEXED BY orchestration_v2_projection_run_attempts_thread_idx
         WHERE thread_id = :thread",
    );
    let required_runs = if window.required_run_id.is_none() {
        ""
    } else {
        "UNION
         SELECT json_extract(payload_json, '$.rootNodeId') FROM orchestration_v2_projection_runs
         WHERE run_id = :required_run AND +thread_id = :thread"
    };
    let sql = format!(
        "WITH RECURSIVE retained(node_id) AS (
          SELECT value FROM json_each(:nodes)
          UNION
          SELECT node_id FROM orchestration_v2_projection_nodes AS live
            {LIVE_NODES}
          WHERE thread_id = :thread AND status IN ('pending','starting','running','waiting')
            AND NOT {live}
          UNION
          -- A subagent's own turns have no run, and its status is read from the last one's root.
          -- No item is sure to lead there once old tool calls of it were deleted.
          SELECT node_id FROM (
            SELECT node_id FROM orchestration_v2_projection_nodes
              INDEXED BY orchestration_v2_projection_nodes_thread_run_idx
            WHERE thread_id = :thread AND run_id IS NULL AND kind = 'root_turn'
              AND EXISTS (SELECT 1 FROM orchestration_v2_projection_metadata
                WHERE projection_name = '{DELETED_STEPS}' || :thread)
            ORDER BY COALESCE(started_at, '') DESC, node_id DESC LIMIT 1
          )
          UNION
          SELECT root_node_id FROM orchestration_v2_projection_run_attempts
            INDEXED BY orchestration_v2_projection_run_attempts_live_idx
          WHERE thread_id = :thread AND status IN ('pending','starting','running','waiting')
          UNION
          SELECT root_node_id FROM orchestration_v2_projection_run_attempts
            INDEXED BY orchestration_v2_projection_run_attempts_thread_idx
          WHERE thread_id = :thread
            AND run_id IN (SELECT value FROM json_each(:runs))
          {required_attempts}
          UNION
          SELECT json_extract(payload_json, '$.rootNodeId') FROM orchestration_v2_projection_runs
            INDEXED BY orchestration_v2_projection_runs_thread_status_idx
          WHERE thread_id = :thread
            AND status IN ('queued','preparing','starting','running','waiting')
          UNION
          SELECT json_extract(payload_json, '$.rootNodeId') FROM orchestration_v2_projection_runs
          WHERE run_id IN (SELECT value FROM json_each(:runs))
            AND +thread_id = :thread
          {required_runs}
          UNION
          SELECT node_id FROM orchestration_v2_projection_runtime_requests
          WHERE thread_id = :thread AND status IN ('pending','waiting')
          UNION
          SELECT parent_node_id FROM orchestration_v2_projection_subagents
          WHERE thread_id = :thread AND status IN ('pending','starting','running','waiting')
          UNION
          SELECT node_id FROM orchestration_v2_projection_provider_turns
            INDEXED BY orchestration_v2_projection_provider_turns_live_idx
          WHERE thread_id = :thread AND status IN ('starting','running','waiting')
          UNION
          SELECT parent.parent_node_id FROM orchestration_v2_projection_nodes AS parent
          INNER JOIN retained ON parent.node_id = retained.node_id
          WHERE parent.thread_id = :thread AND parent.parent_node_id IS NOT NULL
        )
        SELECT retained.node_id
        FROM retained
        LEFT JOIN orchestration_v2_projection_nodes AS node
          ON node.node_id = retained.node_id AND node.thread_id = :thread
        WHERE retained.node_id IS NOT NULL
        ORDER BY COALESCE(node.started_at, ''), retained.node_id ASC"
    );
    let mut params = params.to_vec();
    params.push((":nodes", Value::Text(cohort_nodes.to_owned())));
    named(conn, &sql, &params)
}

/// The records a snapshot window needs beside its items.
pub fn windowed(conn: &Connection, thread_id: &ThreadId, window: &Window) -> Result<Projection> {
    let mut projection = Projection::of(thread(conn, thread_id)?);
    projection.turn_items = window_items(conn, thread_id, window)?;
    let items = &projection.turn_items;
    let cohort_runs = cohort(items, |item| item::run_id(item).map(|id| id.as_str()));
    let todo = latest_todo_list(conn, thread_id)?;
    let mut params = window_params(thread_id, window, &cohort_runs, todo.as_ref());
    let cohort_nodes = cohort(items, |item| item::node_id(item).map(|id| id.as_str()));
    let node_ids = window_node_ids(conn, window, &cohort_nodes, &params)?;
    params.extend([
        (
            ":nodes",
            Value::Text(id_list(node_ids.iter().map(String::as_str))),
        ),
        (
            ":threads",
            Value::Text(cohort(items, item::provider_thread_id)),
        ),
        (":turns", Value::Text(cohort(items, item::provider_turn_id))),
        (
            ":messages",
            Value::Text(cohort(items, |item| {
                item::message_id(item).map(|id| id.as_str())
            })),
        ),
        (":plans", Value::Text(cohort(items, plan_id))),
        (":checkpoints", Value::Text(cohort(items, checkpoint_id))),
        (":handoffs", Value::Text(cohort(items, handoff_id))),
    ]);

    projection.runs = window_runs(conn, window, todo.as_ref(), &params)?;
    projection.attempts = named_all(conn, WINDOW_ATTEMPTS, &params)?;
    // The retained ids lead, so each node is found by its primary key.
    projection.nodes = named_all(
        conn,
        "SELECT node.payload_json
         FROM json_each(:nodes) AS retained
         CROSS JOIN orchestration_v2_projection_nodes AS node
           ON node.node_id = retained.value
         WHERE node.thread_id = :thread
         ORDER BY retained.key",
        &params,
    )?;
    projection.subagents = named_all(
        conn,
        "SELECT payload_json FROM orchestration_v2_projection_subagents
         -- Skip the parent node probes entirely on threads without tasks.
         WHERE EXISTS (
           SELECT 1 FROM orchestration_v2_projection_subagents WHERE thread_id = :thread
         ) AND rowid IN (
           SELECT rowid FROM orchestration_v2_projection_subagents
           WHERE thread_id = :thread
             AND status IN ('pending','starting','running','waiting','idle')
           UNION ALL
           SELECT rowid FROM orchestration_v2_projection_subagents
           WHERE thread_id = :thread
             AND run_id IN (SELECT value FROM json_each(:runs))
           UNION ALL
           SELECT rowid FROM orchestration_v2_projection_subagents
           WHERE parent_node_id IN (SELECT value FROM json_each(:nodes))
         )
           AND +thread_id = :thread
         ORDER BY COALESCE(started_at, ''), subagent_id ASC",
        &params,
    )?;
    projection.provider_sessions = named_all(
        conn,
        "SELECT sessions.payload_json
         FROM orchestration_v2_projection_provider_sessions AS sessions
         INNER JOIN orchestration_v2_projection_provider_session_bindings AS bindings
           ON bindings.provider_session_id = sessions.provider_session_id
         WHERE bindings.thread_id = :thread
           AND (
             sessions.status IN ('starting','running','waiting')
             OR sessions.provider_session_id IN (
               SELECT threads.provider_session_id
               FROM json_each(:threads) AS wanted
               CROSS JOIN orchestration_v2_projection_provider_threads AS threads
                 ON threads.provider_thread_id = wanted.value
             )
           )
         ORDER BY sessions.updated_at ASC, sessions.provider_session_id ASC",
        &params,
    )?;
    projection.provider_threads = named_all(
        conn,
        "SELECT payload_json FROM orchestration_v2_projection_provider_threads
         WHERE (thread_id = :thread AND status = 'active')
           OR provider_thread_id IN (SELECT value FROM json_each(:threads))
           OR rowid IN (
             SELECT rowid FROM orchestration_v2_projection_provider_threads
             WHERE owner_node_id IN (SELECT value FROM json_each(:nodes))
           )
           OR (thread_id = :thread AND provider_thread_id = :todo_thread)
         ORDER BY COALESCE(first_run_ordinal, 0), provider_thread_id ASC",
        &params,
    )?;
    projection.provider_turns = named_all(
        conn,
        "SELECT payload_json FROM orchestration_v2_projection_provider_turns
         WHERE rowid IN (
           SELECT rowid FROM orchestration_v2_projection_provider_turns
             INDEXED BY orchestration_v2_projection_provider_turns_live_idx
           WHERE thread_id = :thread AND status IN ('starting','running','waiting')
           UNION ALL
           SELECT rowid FROM orchestration_v2_projection_provider_turns
           WHERE provider_turn_id IN (SELECT value FROM json_each(:turns))
           UNION ALL
           SELECT rowid FROM orchestration_v2_projection_provider_turns
             INDEXED BY orchestration_v2_projection_provider_turns_node_idx
           WHERE node_id IN (SELECT value FROM json_each(:nodes))
         )
           AND +thread_id = :thread
         ORDER BY provider_thread_id ASC, ordinal ASC",
        &params,
    )?;
    projection.runtime_requests = named_all(
        conn,
        "SELECT payload_json FROM orchestration_v2_projection_runtime_requests
         WHERE thread_id = :thread
           AND (status IN ('pending','waiting')
             OR node_id IN (SELECT value FROM json_each(:nodes))
             OR provider_turn_id IN (SELECT value FROM json_each(:turns)))
         ORDER BY created_at ASC, runtime_request_id ASC",
        &params,
    )?;
    let latest_todo = todo_list_of_settled_run("plan");
    // The selected list stays last within its run for consumers that take the last.
    projection.plans = named_all(
        conn,
        &format!(
            "SELECT payload_json FROM orchestration_v2_projection_plans AS plan
             WHERE plan.thread_id = :thread
               AND (
                 (plan.status = 'active' AND NOT {latest_todo})
                 OR plan.plan_id = :todo_plan
                 OR plan.plan_id IN (SELECT value FROM json_each(:plans))
               )
             ORDER BY CASE WHEN plan_id = :todo_plan THEN :todo_last_plan ELSE plan_id END ASC,
               plan_id = :todo_plan ASC"
        ),
        &params,
    )?;
    projection.checkpoint_scopes = named_all(
        conn,
        "SELECT payload_json FROM orchestration_v2_projection_checkpoint_scopes
         WHERE thread_id = :thread
           AND (run_id IN (SELECT value FROM json_each(:runs))
             OR node_id IN (SELECT value FROM json_each(:nodes))
             -- A repository scope names the run that first used it; every later
             -- run's checkpoints still need its label.
             OR kind = 'manual')
         ORDER BY ordinal_within_parent ASC, scope_id ASC",
        &params,
    )?;
    projection.checkpoints = named_all(
        conn,
        "SELECT payload_json FROM orchestration_v2_projection_checkpoints
         WHERE rowid IN (
           SELECT rowid FROM orchestration_v2_projection_checkpoints
             INDEXED BY orchestration_v2_projection_checkpoints_live_idx
           WHERE thread_id = :thread AND status IN ('pending','capturing')
           UNION ALL
           SELECT rowid FROM orchestration_v2_projection_checkpoints
             INDEXED BY orchestration_v2_projection_checkpoints_baseline_idx
           WHERE thread_id = :thread
             AND run_id IS NULL AND ordinal_within_scope = 0 AND status = 'ready'
           UNION ALL
           -- The diff of the last finished turn stays in reach during a long run.
           SELECT rowid FROM (
             SELECT rowid FROM orchestration_v2_projection_checkpoints
               INDEXED BY orchestration_v2_projection_checkpoints_latest_ready_idx
             WHERE thread_id = :thread AND status = 'ready'
               AND app_run_ordinal IS NOT NULL
             ORDER BY app_run_ordinal DESC LIMIT 1
           )
           UNION ALL
           SELECT rowid FROM orchestration_v2_projection_checkpoints
           WHERE checkpoint_id IN (SELECT value FROM json_each(:checkpoints))
           UNION ALL
           SELECT rowid FROM orchestration_v2_projection_checkpoints
             INDEXED BY orchestration_v2_projection_checkpoints_run_idx
           WHERE run_id IN (SELECT value FROM json_each(:runs))
           UNION ALL
           SELECT rowid FROM orchestration_v2_projection_checkpoints
             INDEXED BY orchestration_v2_projection_checkpoints_node_idx
           WHERE node_id IN (SELECT value FROM json_each(:nodes))
         )
           AND +thread_id = :thread
         ORDER BY scope_id ASC, ordinal_within_scope ASC",
        &params,
    )?;
    // Upstream reads these without the history they replay.
    projection.context_handoffs = named_all(
        conn,
        "SELECT json_replace(
           json_remove(payload_json, '$.history', '$.delivery.omittedItemIds', '$.delivery.runId'),
           '$.delivery.itemIds', json('[]')
         ) AS payload_json
         FROM orchestration_v2_projection_context_handoffs AS handoff
         WHERE handoff.thread_id = :thread
           AND (
             handoff.status IN ('pending', 'ready')
             OR handoff.context_handoff_id IN (SELECT value FROM json_each(:handoffs))
           )
         ORDER BY rowid ASC",
        &params,
    )?;
    let shown = if projection_has_handoffs(items) {
        "status IN ('pending','running','waiting')
           OR json_extract(payload_json, '$.contextHandoffId') IN
             (SELECT value FROM json_each(:handoffs))"
    } else {
        "status IN ('pending','running','waiting')"
    };
    projection.context_transfers = named_all(
        conn,
        &format!(
            "SELECT payload_json FROM orchestration_v2_projection_context_transfers
             WHERE rowid IN (
               SELECT rowid FROM orchestration_v2_projection_context_transfers
               WHERE source_thread_id = :thread AND ({shown})
               UNION ALL
               SELECT rowid FROM orchestration_v2_projection_context_transfers
               WHERE target_thread_id = :thread AND ({shown})
               UNION ALL
               SELECT rowid FROM orchestration_v2_projection_context_transfers
               WHERE target_run_id IN (SELECT value FROM json_each(:runs))
             )
               AND :thread IN (source_thread_id, target_thread_id)
             ORDER BY rowid ASC"
        ),
        &params,
    )?;
    let messages: Vec<Message> = if window.prune_off_window_messages {
        pruned_messages(conn, &projection)?
    } else {
        // Looked up by key and by live run: one filter over the thread would
        // read every message it ever had.
        named_all(
            conn,
            "SELECT payload_json FROM (
               SELECT message.payload_json, message.created_at, message.message_id
               FROM json_each(:messages) AS wanted
               CROSS JOIN orchestration_v2_projection_messages AS message
                 ON message.message_id = wanted.value
               WHERE message.thread_id = :thread
               UNION
               SELECT message.payload_json, message.created_at, message.message_id
               FROM orchestration_v2_projection_runs AS run
               CROSS JOIN orchestration_v2_projection_messages AS message
                 ON message.run_id = run.run_id
               WHERE run.thread_id = :thread
                 AND run.status IN ('queued', 'preparing', 'starting', 'running', 'waiting')
                 AND message.thread_id = :thread
             )
             ORDER BY created_at ASC, message_id ASC",
            &params,
        )?
    };
    projection.messages = sort_messages(messages, &projection.turn_items);
    Ok(projection)
}

fn projection_has_handoffs(items: &[Item]) -> bool {
    items.iter().any(|item| handoff_id(item).is_some())
}

fn task_run_id(task: &BackgroundTask) -> Option<&str> {
    let run_id = match task {
        BackgroundTask::Subagent(task) => &task.run_id,
        BackgroundTask::Command(task) => &task.run_id,
        BackgroundTask::Monitor(task) => &task.run_id,
        BackgroundTask::BackgroundTask(task) => &task.run_id,
    };
    run_id.as_ref().and_then(Option::as_deref)
}

fn pending_task_runs(thread: &ProviderThread) -> impl Iterator<Item = &str> {
    thread
        .pending_background_tasks
        .iter()
        .filter_map(task_run_id)
}

/// A provider's own subagent thread is opened by its first message.
fn is_provider_native_subagent(thread: &Thread) -> bool {
    use talia_contracts::{
        OrchestrationV2AppThreadLineageRelationshipToParent as Relationship,
        OrchestrationV2CreationSource as CreationSource,
    };
    thread.lineage.relationship_to_parent == Some(Relationship::Subagent)
        && thread.creation_source == CreationSource::Provider
}

/// The messages a window that leaves the others out still needs
/// (`ProjectionStore.ts:6540-6690`).
fn pruned_messages(conn: &Connection, projection: &Projection) -> Result<Vec<Message>> {
    let mut wanted: Vec<&str> = Vec::new();
    for item in &projection.turn_items {
        wanted.extend(item::message_id(item).map(|id| id.as_str()));
    }
    let mut loaded = HashSet::new();
    let mut live: Vec<&str> = Vec::new();
    let mut latest_assistant: Vec<&str> = Vec::new();
    let mut latest_run: Option<&talia_model::Run> = None;
    for run in &projection.runs {
        loaded.insert(run.id.as_str());
        wanted.push(run.user_message_id.as_str());
        if let Some(Some(cohort)) = &run.delegated_completion
            && let Some(delivery) = &cohort.delivery
        {
            wanted.push(delivery.message_id.as_str());
        }
        if latest_run.is_none_or(|latest| run.ordinal > latest.ordinal) {
            latest_run = Some(run);
        }
        if matches!(
            run.status,
            RunStatus::Queued
                | RunStatus::Preparing
                | RunStatus::Starting
                | RunStatus::Running
                | RunStatus::Waiting
        ) {
            live.push(run.id.as_str());
            latest_assistant.push(run.id.as_str());
        }
    }
    latest_assistant.extend(latest_run.map(|run| run.id.as_str()));
    let mut unloaded: Vec<&str> = Vec::new();
    let task_runs = projection
        .provider_threads
        .iter()
        .flat_map(pending_task_runs);
    let checkpoint_runs = projection
        .checkpoints
        .iter()
        .filter_map(|checkpoint| checkpoint.run_id.as_ref().map(|id| id.as_str()));
    for run in task_runs.chain(checkpoint_runs) {
        latest_assistant.push(run);
        if !loaded.contains(run) {
            unloaded.push(run);
        }
    }
    for handoff in &projection.context_handoffs {
        wanted.extend(handoff.summary_message_id.as_ref().map(|id| id.as_str()));
    }

    let distinct = |ids: Vec<&str>| {
        let mut seen = HashSet::new();
        id_list(ids.into_iter().filter(|id| seen.insert(*id)))
    };
    let mut params = vec![(
        ":thread",
        Value::Text(projection.thread.id.as_str().to_owned()),
    )];
    let mut branches: Vec<&str> = Vec::new();
    if !wanted.is_empty() {
        params.push((":wanted", Value::Text(distinct(wanted))));
        branches.push(
            "SELECT message.payload_json, message.created_at, message.message_id
             FROM json_each(:wanted) AS wanted
             CROSS JOIN orchestration_v2_projection_messages AS message
               ON message.message_id = wanted.value
             WHERE message.thread_id = :thread",
        );
    }
    if !unloaded.is_empty() {
        params.push((":unloaded", Value::Text(distinct(unloaded))));
        branches.push(
            "SELECT message.payload_json, message.created_at, message.message_id
             FROM json_each(:unloaded) AS extra_run
             CROSS JOIN orchestration_v2_projection_runs AS run
               ON run.run_id = extra_run.value
             CROSS JOIN orchestration_v2_projection_messages AS message
               ON message.message_id = json_extract(run.payload_json, '$.userMessageId')
             WHERE run.thread_id = :thread
               AND message.thread_id = :thread",
        );
    }
    if !live.is_empty() {
        params.push((":live", Value::Text(distinct(live))));
        branches.push(
            "SELECT message.payload_json, message.created_at, message.message_id
             FROM json_each(:live) AS active_run
             CROSS JOIN orchestration_v2_projection_messages AS message
               INDEXED BY orchestration_v2_projection_messages_run_idx
               ON message.run_id = active_run.value
             WHERE message.thread_id = :thread
               AND (message.role = 'user' OR message.streaming = 1)",
        );
    }
    branches.push(
        "SELECT payload_json, created_at, message_id FROM (
           SELECT message.payload_json, message.created_at, message.message_id
           FROM orchestration_v2_projection_messages AS message
             INDEXED BY orchestration_v2_projection_messages_latest_user_idx
           WHERE message.thread_id = :thread
             AND message.role = 'user'
           ORDER BY message.updated_at DESC, message.message_id DESC
           LIMIT 1
         )",
    );
    if is_provider_native_subagent(&projection.thread) {
        branches.push(
            "SELECT payload_json, created_at, message_id FROM (
               SELECT message.payload_json, message.created_at, message.message_id
               FROM orchestration_v2_projection_messages AS message
                 INDEXED BY orchestration_v2_projection_messages_thread_created_idx
               WHERE message.thread_id = :thread
                 AND message.role = 'user'
               ORDER BY message.created_at ASC, message.message_id ASC
               LIMIT 1
             )",
        );
    }
    if !latest_assistant.is_empty() {
        params.push((":latest_assistant", Value::Text(distinct(latest_assistant))));
        branches.push(
            "SELECT message.payload_json, message.created_at, message.message_id
             FROM json_each(:latest_assistant) AS target_run
             CROSS JOIN orchestration_v2_projection_messages AS message
               ON message.message_id = (
                 SELECT candidate.message_id
                 FROM orchestration_v2_projection_messages AS candidate
                   INDEXED BY orchestration_v2_projection_messages_run_idx
                 WHERE candidate.run_id = target_run.value
                   AND candidate.thread_id = :thread
                   AND candidate.role = 'assistant'
                   AND candidate.streaming = 0
                 ORDER BY candidate.created_at DESC, candidate.message_id DESC
                 LIMIT 1
               )
             WHERE message.thread_id = :thread",
        );
    }
    named_all(
        conn,
        &format!(
            "SELECT payload_json FROM ({})
             ORDER BY created_at ASC, message_id ASC",
            branches.join("\nUNION\n")
        ),
        &params,
    )
}

/// `sortMessagesByTurnItemOrder`: as the items show them, the rest by time.
pub fn sort_messages(mut messages: Vec<Message>, items: &[Item]) -> Vec<Message> {
    let mut ordinals: HashMap<&str, u64> = HashMap::new();
    for item in items {
        if let Some(message) = item::message_id(item) {
            let ordinal = item::ordinal(item);
            ordinals
                .entry(message.as_str())
                .and_modify(|current| *current = (*current).min(ordinal))
                .or_insert(ordinal);
        }
    }
    messages.sort_by(|left, right| {
        let order = |message: &Message| {
            ordinals
                .get(message.id.as_str())
                .copied()
                .unwrap_or(u64::MAX)
        };
        order(left)
            .cmp(&order(right))
            .then_with(|| left.created_at.cmp(&right.created_at))
            .then_with(|| talia_prims::collate::locale_compare(left.id.as_str(), right.id.as_str()))
    });
    messages
}

#[cfg(test)]
mod tests {
    use talia_store::{Options, StateDir, Store};

    use super::*;

    /// A page is chosen from columns, and from the few fields of a message that
    /// say which it is: what another row holds is not decoded.
    #[tokio::test]
    async fn a_choice_reads_no_more_of_a_row_than_it_asks() -> anyhow::Result<()> {
        let home = tempfile::tempdir()?;
        let store = Store::open(Options::new(StateDir::new(home.path()))).await?;
        // Nothing here is a whole record, and most of it is not even JSON.
        let rows = [
            (
                "a",
                "user_message",
                r#"{"messageId":"m-a","createdBy":"agent","inputIntent":"steer"}"#,
            ),
            ("b", "assistant_message", r#"{"messageId":"m-b"}"#),
            ("c", "command_execution", "cut off"),
            ("d", "reasoning", "cut off"),
            ("e", "file_change", "cut off"),
            ("f", "dynamic_tool", "cut off"),
            ("g", "checkpoint", "cut off"),
            ("h", "subagent", "cut off"),
        ];
        store
            .write(move |conn| {
                for (ordinal, (name, kind, payload)) in (10_i64..).zip(rows) {
                    conn.execute(
                        "INSERT INTO orchestration_v2_projection_turn_items (turn_item_id,
                           thread_id, run_id, node_id, ordinal, type, status, updated_at,
                           payload_json)
                         VALUES (?1, 't', 'r', NULL, ?2, ?3, 'running', '', ?4)",
                        (name, ordinal, kind, payload),
                    )?;
                }
                Ok::<_, Error>(())
            })
            .await?;
        let thread = ThreadId::new("t")?;
        let items = store.read(move |conn| item_index(conn, &thread)).await?;

        let ids: Vec<&str> = items.iter().map(|item| item::id(item).as_str()).collect();
        assert_eq!(ids, ["a", "b", "c", "d", "e", "f", "g", "h"]);
        for (ordinal, item) in (10_u64..).zip(&items) {
            assert_eq!(item::ordinal(item), ordinal);
            assert_eq!(item::run_id(item).map(|run| run.as_str()), Some("r"));
            assert_eq!(item::node_id(item), None);
        }
        let messages: Vec<Option<&str>> = items
            .iter()
            .map(|item| item::message_id(item).map(|message| message.as_str()))
            .collect();
        assert_eq!(messages[..2], [Some("m-a"), Some("m-b")]);
        assert!(!item::is_turn_start(&items[0]) && !item::is_user_turn(&items[0]));
        // What a conversation leaves out stays apart from what it shows.
        let work: Vec<bool> = items
            .iter()
            .map(|item| matches!(**item, TurnItem::CommandExecution(_)))
            .collect();
        assert_eq!(work, [false, false, true, true, true, true, false, false]);
        Ok(())
    }
}
