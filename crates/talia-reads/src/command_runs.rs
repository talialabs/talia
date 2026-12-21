//! What `recentCommandRuns` reads: the runs a decision can depend on, and the
//! prompts and errors of them (`ProjectionStore.ts:5091-5371`).

use std::collections::HashSet;

use talia_contracts::{
    OrchestrationV2TurnItemStatus as ItemStatus,
    OrchestrationV2TurnItemUserMessage as UserMessageItem,
    OrchestrationV2UserMessageInputIntent as InputIntent,
};
use talia_json::utf16::utf16_units;
use talia_kernel::RecentRuns;
use talia_model::*;
use talia_store::rusqlite::{self, Connection};

use crate::error::Failure;
use crate::query::Sql;

const RUNS: &str = "orchestration_v2_projection_runs";

/// The runs a dispatch or a queued start reads (`recentCommandRunIds`). Index
/// seeks only, so it stays bounded on long threads. `for_stop` adds what a
/// Stop touches and leaves queued runs out of "the latest".
pub(crate) fn recent_run_ids(
    conn: &Connection,
    thread_id: &str,
    keep: &RecentRuns,
    for_stop: bool,
) -> Result<Vec<String>, Failure> {
    let mut sql = Sql::new(&format!(
        "SELECT run_id FROM {RUNS} INDEXED BY {RUNS}_recovery_idx WHERE thread_id ="
    ));
    sql.bind(thread_id).push(&format!(
        "AND status IN ('queued', 'preparing', 'starting', 'running', 'waiting')
        UNION
        SELECT run_id FROM {RUNS} INDEXED BY {RUNS}_last_executed_idx WHERE thread_id ="
    ));
    sql.bind(thread_id).push(&format!(
        "AND (completed_at IS NULL) = 1
        AND status <> 'queued'
        AND NOT (status = 'cancelled' AND json_extract(payload_json, '$.startedAt') IS NULL)
        UNION
        SELECT run_id FROM (SELECT run_id FROM {RUNS} WHERE thread_id ="
    ));
    sql.bind(thread_id);
    if for_stop {
        sql.push("AND status <> 'queued'");
    }
    sql.push(&format!(
        "ORDER BY ordinal DESC LIMIT 1)
        UNION
        SELECT run_id FROM (SELECT run_id FROM {RUNS} WHERE thread_id ="
    ))
    .bind(thread_id)
    .push(
        "AND status <> 'queued'
        AND NOT (status = 'cancelled' AND json_extract(payload_json, '$.startedAt') IS NULL)
        ORDER BY completed_at IS NULL DESC, completed_at DESC, ordinal DESC, run_id DESC
        LIMIT 1)",
    );
    if let Some(message_id) = &keep.keep_message_id {
        sql.push(
            "UNION
            SELECT message.run_id FROM orchestration_v2_projection_messages AS message
            WHERE message.message_id =",
        )
        .bind(message_id.as_str())
        .push("AND message.thread_id =")
        .bind(thread_id)
        .push("AND message.run_id IS NOT NULL");
    }
    if for_stop {
        sql.push(&format!(
            "UNION SELECT run_id FROM {RUNS} WHERE thread_id ="
        ))
        .bind(thread_id)
        .push(
            "AND CASE WHEN json_valid(payload_json)
                  THEN json_type(payload_json, '$.delegatedCompletion.delivery') = 'object'
                  ELSE 0 END
                UNION
                SELECT substr(effect_id, length('effect:restart-continuation:') + 1)
                FROM orchestration_v2_effect_outbox
                WHERE thread_id =",
        )
        .bind(thread_id)
        .push(
            "AND status IN ('pending', 'running')
                AND effect_type = 'provider-runtime.continue'
                AND effect_id GLOB 'effect:restart-continuation:*'",
        );
    }
    let mut ids = sql.column::<String>(conn)?;
    ids.extend(keep.keep_run_ids.iter().map(|id| id.as_str().to_owned()));
    let mut seen = HashSet::new();
    ids.retain(|id| seen.insert(id.clone()));
    Ok(ids)
}

/// `turnStartExceptions`. It must match migration 168. Even a completed run
/// can carry work owed to the next prompt.
const TURN_START_EXCEPTIONS: &str = "(status <> 'completed' OR (json_valid(payload_json) AND (
      json_extract(payload_json, '$.freshContext') = 1
      OR json_extract(payload_json, '$.restartCancelledBackgroundWork') IS NOT NULL
      OR json_extract(payload_json, '$.delegatedCompletion.disposition') = 'stopped'
      OR json_extract(payload_json, '$.delegatedCompletion.reopenedAfterStop') = 1
    )))";

/// The runs a dispatch reads beside the recent ones (`dispatchRunIds`).
/// Completion, ordinal and wall-clock start order can all differ for held
/// queues.
pub(crate) fn dispatch_run_ids(
    conn: &Connection,
    thread_id: &str,
    recent: &[String],
) -> Result<Vec<String>, Failure> {
    let mut sql = Sql::new(&format!(
        "SELECT run_id FROM {RUNS} INDEXED BY {RUNS}_turn_start_idx WHERE thread_id ="
    ));
    sql.bind(thread_id).push(&format!(
        "AND {TURN_START_EXCEPTIONS}
        UNION
        SELECT run_id FROM {RUNS} WHERE thread_id ="
    ));
    sql.bind(thread_id).push(&format!(
        "AND ordinal = 1
        UNION
        SELECT run_id FROM (SELECT run_id FROM {RUNS} INDEXED BY {RUNS}_thread_ordinal_idx
        WHERE thread_id ="
    ));
    sql.bind(thread_id).push(&format!(
        "AND status = 'completed' ORDER BY ordinal DESC LIMIT 1)
        UNION
        SELECT run_id FROM (SELECT run_id FROM {RUNS} INDEXED BY {RUNS}_started_idx
        WHERE thread_id ="
    ));
    sql.bind(thread_id).push(&format!(
        "AND status = 'completed' AND json_valid(payload_json)
        ORDER BY json_extract(payload_json, '$.startedAt') DESC, ordinal DESC LIMIT 1)
        UNION
        SELECT run_id FROM (SELECT run_id FROM {RUNS} INDEXED BY {RUNS}_model_anchor_idx
        WHERE thread_id ="
    ));
    sql.bind(thread_id).push(
        "AND status = 'completed' AND model_anchor = 1
        ORDER BY completed_at IS NULL DESC, completed_at DESC, ordinal DESC LIMIT 1)
        UNION
        SELECT json_extract(payload_json, '$.delegatedCompletion.parentRunId')
        FROM orchestration_v2_projection_messages
          INDEXED BY orchestration_v2_projection_messages_run_idx
        WHERE thread_id =",
    );
    sql.bind(thread_id).push("AND run_id IN").each(recent)?;
    sql.push(
        "AND role = 'user'
        AND json_extract(payload_json, '$.delegatedCompletion.parentRunId') IS NOT NULL",
    );
    let mut ids = recent.to_vec();
    ids.extend(sql.column::<Option<String>>(conn)?.into_iter().flatten());
    Ok(ids)
}

/// Where the completed runs that a queued start can ignore end.
pub(crate) struct CompletedFloor {
    pub(crate) keep_from_ordinal: i64,
    pub(crate) completed_at: String,
    pub(crate) started_at: String,
}

struct FloorRow {
    run_id: String,
    user_message_id: Option<String>,
    floor: CompletedFloor,
}

impl talia_store::FromRow for FloorRow {
    fn from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            run_id: row.get("run_id")?,
            user_message_id: row.get("user_message_id")?,
            floor: CompletedFloor {
                keep_from_ordinal: row.get("keep_from_ordinal")?,
                completed_at: row.get("completed_at")?,
                started_at: row.get("started_at")?,
            },
        })
    }
}

/// `completedCommandRunFloor`: `None` when every completed run has to be read.
pub(crate) fn completed_floor(
    conn: &Connection,
    thread_id: &str,
) -> Result<Option<CompletedFloor>, Failure> {
    let mut sql = Sql::new(&format!(
        "WITH latest AS (
          SELECT run_id, ordinal, completed_at, provider_instance_id,
            json_extract(payload_json, '$.userMessageId') AS user_message_id,
            json_extract(payload_json, '$.startedAt') AS started_at
          FROM {RUNS} INDEXED BY {RUNS}_thread_ordinal_idx
          WHERE thread_id ="
    ));
    sql.bind(thread_id).push(&format!(
        "AND status = 'completed'
          ORDER BY ordinal DESC
          LIMIT 1
        )
        SELECT run_id, user_message_id, completed_at, started_at,
          MIN(ordinal, COALESCE((
            SELECT MIN(ordinal) FROM {RUNS} WHERE thread_id ="
    ));
    // A queued run needs every later run to detect whether it was overtaken.
    sql.bind(thread_id).push(
        "AND status = 'queued'
          ), ordinal)) AS keep_from_ordinal
        FROM latest
        WHERE completed_at IS NOT NULL AND started_at IS NOT NULL
          AND provider_instance_id = (
            SELECT json_extract(payload_json, '$.modelSelection.instanceId')
            FROM orchestration_v2_projection_threads
            WHERE thread_id =",
    );
    // A send can resolve to a steer or restart when there is an active run.
    sql.bind(thread_id).push(&format!(
        ") AND NOT EXISTS (
            SELECT 1 FROM {RUNS} WHERE thread_id ="
    ));
    sql.bind(thread_id).push(&format!(
        "AND status IN ('preparing', 'starting', 'running', 'waiting')
          )
          AND NOT EXISTS (
            SELECT 1 FROM {RUNS} AS run WHERE run.thread_id ="
    ));
    sql.bind(thread_id).push(
        "AND run.provider_instance_id IS NOT latest.provider_instance_id
          )
          AND NOT EXISTS (
            SELECT 1 FROM orchestration_v2_projection_provider_threads AS provider_thread
            WHERE provider_thread.thread_id =",
    );
    sql.bind(thread_id).push(&format!(
        "AND provider_thread.owner_node_id IS NULL
              AND provider_thread.provider_instance_id IS NOT latest.provider_instance_id
          )
          AND NOT EXISTS (
            SELECT 1 FROM {RUNS} AS queued
            LEFT JOIN orchestration_v2_projection_messages AS message
              ON message.message_id = json_extract(queued.payload_json, '$.userMessageId')
            WHERE queued.thread_id ="
    ));
    sql.bind(thread_id).push(
        "AND queued.status = 'queued'
              AND (
                json_extract(queued.payload_json, '$.modelSelection.instanceId') IS NOT latest.provider_instance_id OR
                json_extract(message.payload_json, '$.delegatedCompletion') IS NOT NULL OR
                json_extract(message.payload_json, '$.notification') IS NOT NULL
              )
          )",
    );
    let Some(row) = sql.rows::<FloorRow>(conn)?.into_iter().next() else {
        return Ok(None);
    };
    let prompts = command_prompts(conn, thread_id, &[row.run_id])?;
    let shown = prompts.iter().any(|item| {
        matches!(item, TurnItem::UserMessage(prompt)
            if Some(prompt.message_id.as_str()) == row.user_message_id.as_deref()
                && is_shown(prompt))
    });
    Ok(shown.then_some(row.floor))
}

/// The prompts of these runs (`readCommandPrompts`).
pub(crate) fn command_prompts(
    conn: &Connection,
    thread_id: &str,
    run_ids: &[String],
) -> Result<Vec<TurnItem>, Failure> {
    // The fold index holds each row's type. The inline flag is always
    // nonnegative; its predicate makes migration 139's index eligible.
    let mut sql = Sql::new(
        "SELECT payload_json FROM orchestration_v2_projection_turn_items
          INDEXED BY orchestration_v2_projection_turn_items_fold_run_idx
        WHERE thread_id =",
    );
    sql.bind(thread_id)
        .push("AND type = 'user_message' AND inline_work_output >= 0 AND run_id IN")
        .each(run_ids)?;
    sql.payloads(conn)
}

/// The prompts of runs cancelled before they started, which are found by
/// their message.
fn promoted_prompts<'a>(
    conn: &Connection,
    thread_id: &str,
    candidates: impl Iterator<Item = &'a Run>,
) -> Result<Vec<TurnItem>, Failure> {
    let message_ids = candidates
        .filter(|run| run.status == RunStatus::Cancelled && run.started_at.is_none())
        .map(|run| run.user_message_id.as_str())
        .collect::<Vec<_>>();
    if message_ids.is_empty() {
        return Ok(Vec::new());
    }
    let mut sql = Sql::new(
        "SELECT payload_json FROM orchestration_v2_projection_turn_items
          INDEXED BY orchestration_v2_projection_turn_items_message_ordinal_idx
        WHERE thread_id =",
    );
    sql.bind(thread_id)
        .push(
            "AND type IN ('user_message', 'assistant_message')
            AND json_valid(payload_json)
            AND json_extract(payload_json, '$.messageId') IN",
        )
        .each(&message_ids)?;
    sql.push("AND type = 'user_message'");
    sql.payloads(conn)
}

/// `isShownUserMessageItem` (`modelSwitch.ts:14-18`).
fn is_shown(prompt: &UserMessageItem) -> bool {
    let waiting =
        prompt.input_intent == InputIntent::QueuedTurn && prompt.status == ItemStatus::Pending;
    let compaction = prompt.attachments.is_empty()
        && talia_prims::js::to_lower_case(talia_prims::js::trim(&prompt.text)) == "/compact";
    !waiting && !prompt.message_id.as_str().starts_with("async-answer:") && !compaction
}

/// A run that has not been undone and has started or can start.
fn is_model_switch_candidate(run: &Run) -> bool {
    !matches!(run.status, RunStatus::RolledBack | RunStatus::Queued)
}

/// What a command reads of prompts and errors: the failed errors of every run,
/// and the prompts of the recent runs, of fresh-context runs and the first
/// run, and of the newest runs back to the one a model switch is measured
/// from. That one can be older than the recent runs.
pub(crate) fn command_turn_items(
    conn: &Connection,
    thread_id: &str,
    runs: &[Run],
    recent: &[String],
) -> Result<Vec<TurnItem>, Failure> {
    let mut errors_sql = Sql::new(
        "SELECT payload_json FROM orchestration_v2_projection_turn_items
          INDEXED BY orchestration_v2_projection_turn_items_failed_error_idx
        WHERE thread_id =",
    );
    errors_sql
        .bind(thread_id)
        .push("AND type = 'error' AND status = 'failed'");
    let mut result: Vec<TurnItem> = errors_sql.payloads(conn)?;

    let mut read = recent.iter().cloned().collect::<HashSet<_>>();
    let mut read_order = recent.to_vec();
    for run in runs {
        if (run.fresh_context == Some(Some(true)) || run.ordinal == 1)
            && read.insert(run.id.as_str().to_owned())
        {
            read_order.push(run.id.as_str().to_owned());
        }
    }

    let mut prompts = Prompts::default();
    prompts.append(command_prompts(conn, thread_id, &read_order)?);
    let chosen = runs.iter().filter(|run| read.contains(run.id.as_str()));
    prompts.append(promoted_prompts(conn, thread_id, chosen)?);

    let mut newest_first = runs
        .iter()
        .filter(|run| is_model_switch_candidate(run))
        .collect::<Vec<_>>();
    // `runRanAfter`: a run that has not ended ran last, then the later end,
    // then the later run.
    newest_first.sort_by_key(|run| {
        std::cmp::Reverse((run.completed_at.is_none(), run.completed_at, run.ordinal))
    });

    // The batches double, so a thread with no such run takes few queries.
    let (mut start, mut size) = (0, 1);
    while start < newest_first.len() {
        let batch = &newest_first[start..(start + size).min(newest_first.len())];
        let unread = batch
            .iter()
            .filter(|run| !read.contains(run.id.as_str()))
            .copied()
            .collect::<Vec<_>>();
        if !unread.is_empty() {
            let ids = unread
                .iter()
                .map(|run| run.id.as_str().to_owned())
                .collect::<Vec<_>>();
            read.extend(ids.iter().cloned());
            prompts.append(command_prompts(conn, thread_id, &ids)?);
            prompts.append(promoted_prompts(conn, thread_id, unread.into_iter())?);
        }
        let anchors = batch.iter().any(|run| {
            prompts.shown.contains(run.user_message_id.as_str()) || run.context_handoff_id.is_some()
        });
        if anchors {
            break;
        }
        start += size;
        size *= 2;
    }

    result.append(&mut prompts.items);
    result.sort_by(|left, right| {
        ordinal_and_id(left)
            .0
            .cmp(&ordinal_and_id(right).0)
            .then_with(|| {
                utf16_units(ordinal_and_id(left).1).cmp(utf16_units(ordinal_and_id(right).1))
            })
    });
    Ok(result)
}

/// The ordinal and id of the two kinds of item a command reads.
fn ordinal_and_id(item: &TurnItem) -> (u64, &str) {
    match item {
        TurnItem::UserMessage(item) => (item.ordinal, item.id.as_str()),
        TurnItem::Error(item) => (item.ordinal, item.id.as_str()),
        _ => (0, ""),
    }
}

/// Prompts without repeats, and the messages of the shown ones.
#[derive(Default)]
struct Prompts {
    items: Vec<TurnItem>,
    seen: HashSet<String>,
    shown: HashSet<String>,
}

impl Prompts {
    fn append(&mut self, more: Vec<TurnItem>) {
        for item in more {
            let TurnItem::UserMessage(prompt) = &item else {
                continue;
            };
            if is_shown(prompt) {
                self.shown.insert(prompt.message_id.as_str().to_owned());
            }
            if self.seen.insert(prompt.id.as_str().to_owned()) {
                self.items.push(item);
            }
        }
    }
}
