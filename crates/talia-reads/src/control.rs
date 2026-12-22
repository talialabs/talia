//! The small reads of single records and facts
//! (`ProjectionStore.ts:8586-9602`).

use std::collections::HashMap;
use std::sync::LazyLock;

use regex::Regex;
use talia_contracts::{
    OrchestrationV2NotificationSource as NotificationSource,
    OrchestrationV2TurnItemNotification as NotificationItem,
};
use talia_kernel::{
    EffectRequest, EffectStatus, FolderUser, ItemTail, ReadError, StoredEffect, cause,
};
use talia_model::*;
use talia_store::rusqlite::{self, Connection};
use talia_store::{FromRow, Json};

use crate::error::Failure;
use crate::query::Sql;

/// `JAVASCRIPT_TRIM_WHITESPACE` (`deferredCommandMessage.ts:2`): what SQLite's
/// `trim` has to be told to take off to match JavaScript's.
pub(crate) const TRIM_WHITESPACE: &str = " \t\n\r\u{b}\u{c}\u{a0}\u{1680}\u{2000}\u{2001}\u{2002}\u{2003}\u{2004}\u{2005}\u{2006}\u{2007}\u{2008}\u{2009}\u{200a}\u{2028}\u{2029}\u{202f}\u{205f}\u{3000}\u{feff}";

/// `hasProviderThread`. Upstream asks for the id alone: a deleted thread's
/// provider records stay, and the new thread of an import may not exist yet.
pub(crate) fn has_provider_thread(
    conn: &Connection,
    provider_thread_id: &ProviderThreadId,
) -> Result<bool, Failure> {
    let mut sql = Sql::new(
        "SELECT 1 FROM orchestration_v2_projection_provider_threads WHERE provider_thread_id =",
    );
    sql.bind(provider_thread_id.as_str());
    Ok(!sql.column::<i64>(conn)?.is_empty())
}

/// `listLiveNestedThreads`: subagents and side chats share their parent's
/// root, so the root index bounds the read.
pub(crate) fn live_nested_threads(
    conn: &Connection,
    thread_id: &ThreadId,
) -> Result<Vec<(ThreadId, ThreadId)>, Failure> {
    let mut sql = Sql::new(
        "SELECT t.thread_id, json_extract(t.payload_json, '$.lineage.parentThreadId')
        FROM orchestration_v2_projection_threads t
        WHERE CASE WHEN json_valid(t.payload_json)
            THEN json_extract(t.payload_json, '$.lineage.rootThreadId') END = (
            SELECT json_extract(member.payload_json, '$.lineage.rootThreadId')
            FROM orchestration_v2_projection_threads member
            WHERE member.thread_id =",
    );
    sql.bind(thread_id.as_str()).push(
        ")
          AND t.deleted_at IS NULL
          AND json_extract(t.payload_json, '$.lineage.parentThreadId') IS NOT NULL
          AND (json_extract(t.payload_json, '$.lineage.relationshipToParent') = 'subagent'
            OR json_extract(t.payload_json, '$.lineage.sideChat') = 1)
        ORDER BY t.thread_id",
    );
    sql.rows::<Pair>(conn)?
        .into_iter()
        .map(|Pair(child, parent)| Ok((thread(child)?, thread(parent)?)))
        .collect()
}

#[derive(Clone)]
struct Pair(String, String);

struct ThreadRow {
    thread_id: String,
    project_id: String,
    worktree_path: Option<String>,
    parent_thread_id: Option<String>,
    relationship: Option<String>,
}

impl FromRow for ThreadRow {
    fn from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            thread_id: row.get(0)?,
            project_id: row.get(1)?,
            worktree_path: row.get(2)?,
            parent_thread_id: row.get(3)?,
            relationship: row.get(4)?,
        })
    }
}

/// `getRestoreIsolationThreads` without its shells, `getCheckpointScopeCwds`
/// and `getLiveSessionCwds`.
pub(crate) fn folder_users(conn: &Connection) -> Result<Vec<FolderUser>, Failure> {
    let threads = Sql::new(
        "SELECT t.thread_id, t.project_id,
          json_extract(t.payload_json, '$.worktreePath') AS worktree_path,
          json_extract(t.payload_json, '$.lineage.parentThreadId') AS parent_thread_id,
          json_extract(t.payload_json, '$.lineage.relationshipToParent') AS relationship_to_parent
        FROM orchestration_v2_projection_threads t
        WHERE t.deleted_at IS NULL
        ORDER BY t.archived_at IS NOT NULL, t.updated_at ASC, t.thread_id ASC",
    );
    let scopes = Sql::new(
        "SELECT thread_id, json_extract(payload_json, '$.cwd') AS cwd
        FROM orchestration_v2_projection_checkpoint_scopes",
    );
    let sessions = Sql::new(
        "SELECT binding.thread_id, json_extract(session.payload_json, '$.cwd') AS cwd
        FROM orchestration_v2_projection_provider_sessions AS session
        JOIN orchestration_v2_projection_provider_session_bindings AS binding
          ON binding.provider_session_id = session.provider_session_id
        WHERE session.rowid IN (
          SELECT rowid FROM orchestration_v2_projection_provider_sessions
            INDEXED BY orchestration_v2_projection_provider_sessions_instance_status_idx
          WHERE status <> 'stopped'
        ) AND json_extract(session.payload_json,
          '$.capabilities.sessions.supportsMultipleProviderThreadsPerSession') = 0",
    );
    let mut folders: HashMap<String, Vec<String>> = HashMap::new();
    for Pair(thread_id, cwd) in [scopes.rows(conn)?, sessions.rows(conn)?].concat() {
        folders.entry(thread_id).or_default().push(cwd);
    }
    let rows = threads.rows::<ThreadRow>(conn)?.into_iter();
    rows.map(|row| {
        Ok(FolderUser {
            other_folders: folders.remove(&row.thread_id).unwrap_or_default(),
            thread_id: thread(row.thread_id)?,
            project_id: ProjectId::new(row.project_id).map_err(failed)?,
            worktree_path: row.worktree_path,
            parent_thread_id: row.parent_thread_id.map(thread).transpose()?,
            is_subagent: row.relationship.as_deref() == Some("subagent"),
        })
    })
    .collect()
}

impl FromRow for Pair {
    fn from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self(row.get(0)?, row.get(1)?))
    }
}

fn thread(id: String) -> Result<ThreadId, Failure> {
    ThreadId::new(id).map_err(|error| failed(error).into())
}

fn failed(error: impl std::error::Error + Send + Sync + 'static) -> ReadError {
    ReadError::Failed {
        cause: cause(error),
    }
}

const EFFECT_COLUMNS: &str = "SELECT effect_id, thread_id, payload_json, status, attempt_count, \
     created_at FROM orchestration_v2_effect_outbox";

/// `EffectOutbox.get`.
pub(crate) fn stored_effect(
    conn: &Connection,
    effect_id: &str,
) -> Result<Option<StoredEffect>, Failure> {
    let mut sql = Sql::new(EFFECT_COLUMNS);
    sql.push("WHERE effect_id =").bind(effect_id);
    Ok(effects(conn, &sql)?.into_iter().next())
}

/// `EffectOutbox.listByCommandId`.
pub(crate) fn command_effects(
    conn: &Connection,
    command_id: &CommandId,
) -> Result<Vec<StoredEffect>, Failure> {
    let mut sql = Sql::new(EFFECT_COLUMNS);
    sql.push("WHERE command_id =")
        .bind(command_id.as_str())
        .push("ORDER BY created_at ASC, effect_id ASC");
    effects(conn, &sql)
}

/// `EffectOutbox.firstSteers`.
pub(crate) fn first_steers(
    conn: &Connection,
    thread_id: &ThreadId,
    message_ids: &[MessageId],
) -> Result<Vec<StoredEffect>, Failure> {
    if message_ids.is_empty() {
        return Ok(Vec::new());
    }
    let mut sql = Sql::new(EFFECT_COLUMNS);
    sql.push(
        "WHERE rowid IN (
          SELECT MIN(rowid) FROM orchestration_v2_effect_outbox
          WHERE thread_id =",
    )
    .bind(thread_id.as_str())
    .push(
        "AND effect_type = 'provider-turn.steer'
            AND json_extract(payload_json, '$.messageId') IN",
    )
    .each(message_ids)?
    .push(
        "GROUP BY json_extract(payload_json, '$.messageId')
        )",
    );
    effects(conn, &sql)
}

fn effects(conn: &Connection, sql: &Sql) -> Result<Vec<StoredEffect>, Failure> {
    sql.rows::<EffectRow>(conn)?
        .into_iter()
        .map(|row| {
            let status = match row.status.as_str() {
                "pending" => EffectStatus::Pending,
                "running" => EffectStatus::Running,
                "succeeded" => EffectStatus::Succeeded,
                "failed" => EffectStatus::Failed,
                "cancelled" => EffectStatus::Cancelled,
                other => return Err(failed(UnknownStatus(other.to_owned())).into()),
            };
            Ok(StoredEffect {
                id: row.id,
                thread_id: thread(row.thread_id)?,
                request: row.request,
                status,
                attempts: row.attempts,
                created_at: Timestamp::parse(&row.created_at).map_err(failed)?,
            })
        })
        .collect()
}

struct EffectRow {
    id: String,
    thread_id: String,
    request: EffectRequest,
    status: String,
    attempts: u32,
    created_at: String,
}

impl FromRow for EffectRow {
    fn from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            id: row.get(0)?,
            thread_id: row.get(1)?,
            request: row.get::<_, Json<EffectRequest>>(2)?.0,
            status: row.get(3)?,
            attempts: row.get(4)?,
            created_at: row.get(5)?,
        })
    }
}

#[derive(Debug, thiserror::Error)]
#[error("Unknown effect status {0}.")]
struct UnknownStatus(String);

/// When the outbox stored the effect.
pub(crate) fn effect_created_at(conn: &Connection, effect_id: &str) -> Result<Timestamp, Failure> {
    let mut sql =
        Sql::new("SELECT created_at FROM orchestration_v2_effect_outbox WHERE effect_id =");
    sql.bind(effect_id);
    let Some(created_at) = sql.column::<String>(conn)?.into_iter().next() else {
        return Err(failed(MissingEffect(effect_id.to_owned())).into());
    };
    Ok(Timestamp::parse(&created_at).map_err(failed)?)
}

#[derive(Debug, thiserror::Error)]
#[error("Effect {0} is not stored.")]
struct MissingEffect(String);

/// `getMessageCount`: messages of any role.
pub(crate) fn message_count(conn: &Connection, thread_id: &ThreadId) -> Result<u64, Failure> {
    let mut sql =
        Sql::new("SELECT COUNT(*) FROM orchestration_v2_projection_messages WHERE thread_id =");
    sql.bind(thread_id.as_str());
    let count = sql.column::<i64>(conn)?.into_iter().next().unwrap_or(0);
    Ok(u64::try_from(count).unwrap_or(0))
}

/// `getForkSourceRunIds`: as recorded when the fork was made, or worked out for
/// one that was stored before.
pub(crate) fn fork_source_run_ids(
    conn: &Connection,
    thread_id: &ThreadId,
) -> Result<Vec<RunId>, Failure> {
    let mut sql = Sql::new(
        "SELECT COALESCE(fork.fork_run_ids_json, (
            SELECT json_group_array(run.run_id)
            FROM orchestration_v2_projection_runs AS run
            WHERE run.thread_id = json_extract(fork.payload_json, '$.forkedFrom.threadId')
              AND run.ordinal <= (
                SELECT ordinal FROM orchestration_v2_projection_runs
                WHERE run_id = json_extract(fork.payload_json, '$.forkedFrom.runId')
              )
              AND NOT COALESCE(
                run.status = 'rolled_back'
                  AND julianday(run.completed_at) < julianday(fork.created_at), 0
              )
        ))
        FROM orchestration_v2_projection_threads AS fork WHERE fork.thread_id =",
    );
    sql.bind(thread_id.as_str());
    match sql.column::<String>(conn)?.into_iter().next() {
        Some(ids) => Ok(serde_json::from_str(&ids)?),
        None => Ok(Vec::new()),
    }
}

/// `isRunShownByLiveFork`: whether the run is not past the last one that a live
/// fork shows (`lastRunsShownByLiveForks`).
pub(crate) fn is_run_shown_by_live_fork(
    conn: &Connection,
    thread_id: &ThreadId,
    run_id: &RunId,
) -> Result<bool, Failure> {
    const SHOWN: &str = "WITH RECURSIVE showing(thread_id, deleted_at, through) AS (
          SELECT fork.thread_id, fork.deleted_at, fork_run.ordinal
          FROM orchestration_v2_projection_context_transfers AS transfer
          JOIN orchestration_v2_projection_threads AS fork
            ON fork.thread_id = transfer.target_thread_id
          JOIN orchestration_v2_projection_runs AS fork_run
            ON fork_run.run_id = json_extract(fork.payload_json, '$.forkedFrom.runId')
          WHERE transfer.source_thread_id = ?1
            AND transfer.type = 'fork'
            AND fork_run.thread_id = ?1
            AND json_extract(fork.payload_json, '$.forkedFrom.type') = 'run'
            AND json_extract(fork.payload_json, '$.forkedFrom.threadId') = ?1
            AND json_extract(fork.payload_json, '$.lineage.sideChat') IS NOT 1
          UNION
          SELECT child.thread_id, child.deleted_at, showing.through
          FROM showing
          JOIN orchestration_v2_projection_context_transfers AS transfer
            ON transfer.source_thread_id = showing.thread_id AND transfer.type = 'fork'
          JOIN orchestration_v2_projection_threads AS child
            ON child.thread_id = transfer.target_thread_id
          WHERE json_extract(child.payload_json, '$.forkedFrom.type') = 'run'
            AND json_extract(child.payload_json, '$.forkedFrom.threadId') = showing.thread_id
            AND json_extract(child.payload_json, '$.lineage.sideChat') IS NOT 1
        )
        SELECT EXISTS (
          SELECT 1 FROM orchestration_v2_projection_runs
          WHERE thread_id = ?1 AND run_id = ?2
            AND ordinal <= (SELECT MAX(through) FROM showing WHERE deleted_at IS NULL)
        )";
    let mut shown = conn.prepare_cached(SHOWN)?;
    Ok(shown.query_row([thread_id.as_str(), run_id.as_str()], |row| row.get(0))?)
}

/// `EffectOutbox.get`, narrowed to the status its callers look at.
pub(crate) fn effect_is_unsettled(conn: &Connection, effect_id: &str) -> Result<bool, Failure> {
    let mut sql = Sql::new("SELECT 1 FROM orchestration_v2_effect_outbox WHERE effect_id =");
    sql.bind(effect_id)
        .push("AND status IN ('pending', 'running') LIMIT 1");
    Ok(!sql.column::<i64>(conn)?.is_empty())
}

/// `hasPendingDelegatedCompletion`.
pub(crate) fn owes_delegated_result(
    conn: &Connection,
    child_id: &ThreadId,
) -> Result<bool, Failure> {
    let mut sql = Sql::new(
        "SELECT 1 FROM orchestration_v2_projection_subagents AS task
        LEFT JOIN orchestration_v2_projection_runs AS owner ON owner.run_id = task.run_id
        WHERE task.child_thread_id =",
    );
    sql.bind(child_id.as_str()).push(
        "AND task.origin = 'app_owned'
          AND (json_extract(task.payload_json, '$.result') IS NULL
            OR (task.completion_delivery_state = 'claimed'
              AND json_extract(owner.payload_json, '$.delegatedCompletion.disposition') = 'open'
              AND json_type(owner.payload_json, '$.delegatedCompletion.delivery') = 'object'))
        LIMIT 1",
    );
    Ok(!sql.column::<i64>(conn)?.is_empty())
}

/// `EffectOutbox.listByCommandId`, narrowed the same way.
pub(crate) fn command_has_unsettled_effects(
    conn: &Connection,
    command_id: &CommandId,
) -> Result<bool, Failure> {
    let mut sql = Sql::new("SELECT 1 FROM orchestration_v2_effect_outbox WHERE command_id =");
    sql.bind(command_id.as_str())
        .push("AND status IN ('pending', 'running') LIMIT 1");
    Ok(!sql.column::<i64>(conn)?.is_empty())
}

/// `getTurnItemTail`. The index is walked backwards from the newest item, so a
/// page costs its own rows however long the thread is.
pub(crate) fn turn_item_tail(
    conn: &Connection,
    thread_id: &ThreadId,
    tail: &ItemTail,
) -> Result<Vec<TurnItem>, Failure> {
    if tail.run_ids.is_empty() || tail.types.is_empty() {
        return Ok(Vec::new());
    }
    let run_ids: Vec<&RunId> = tail.run_ids.iter().flatten().collect();
    let with_imported = run_ids.len() < tail.run_ids.len();
    let mut sql = Sql::new(
        "SELECT payload_json FROM orchestration_v2_projection_turn_items
           INDEXED BY orchestration_v2_projection_turn_items_window_ordinal_idx
         WHERE thread_id =",
    );
    sql.bind(thread_id.as_str())
        .push("AND inline_work_output >= 0 AND type IN")
        .each(&tail.types)?
        .push(match with_imported {
            true => "AND (run_id IS NULL OR run_id IN",
            false => "AND (run_id IN",
        })
        .each(&run_ids)?
        .push(")");
    if let Some((ordinal, id)) = &tail.before {
        sql.push("AND (ordinal, turn_item_id) < (")
            .integer(*ordinal)
            .push(",")
            .bind(id.as_str())
            .push(")");
    }
    if !with_imported {
        // Ends the walk where the runs begin.
        sql.push(
            "AND ordinal >= (SELECT MIN((
               SELECT MIN(ordinal) FROM orchestration_v2_projection_turn_items
               WHERE run_id = wanted.value
             )) FROM json_each(",
        );
        sql.bind_list(&run_ids)?;
        sql.push(") AS wanted)");
    }
    sql.push("ORDER BY ordinal DESC, turn_item_id DESC LIMIT")
        .integer(tail.limit);
    sql.payloads(conn)
}

pub(crate) fn turn_item(
    conn: &Connection,
    thread_id: &ThreadId,
    item_id: &TurnItemId,
) -> Result<Option<TurnItem>, Failure> {
    let mut sql = Sql::new(
        "SELECT payload_json FROM orchestration_v2_projection_turn_items WHERE turn_item_id =",
    );
    sql.bind(item_id.as_str())
        .push("AND thread_id =")
        .bind(thread_id.as_str());
    let Some(mut item) = sql.payloads::<TurnItem>(conn)?.into_iter().next() else {
        return Ok(None);
    };
    if let TurnItem::Notification(notification) = &mut item {
        let has_detail = notification
            .detail
            .iter()
            .flatten()
            .any(|detail| !talia_prims::js::trim(detail).is_empty());
        if !has_detail
            && let Some(run_id) = notification.run_id.clone()
            && let Some(prefix) = truncated_command_prefix(notification)
            && let Some(command) = command_starting_with(conn, notification, &run_id, &prefix)?
        {
            notification.detail = Some(Some(command));
        }
    }
    Ok(Some(item))
}

/// The one command of the run that a notice cut short names. The legacy notice
/// has no command id; a unique prefix within the same run is enough.
fn command_starting_with(
    conn: &Connection,
    notification: &NotificationItem,
    run_id: &RunId,
    prefix: &str,
) -> Result<Option<String>, Failure> {
    let mut sql = Sql::new("SELECT DISTINCT trim(json_extract(payload_json, '$.input'),");
    sql.bind(TRIM_WHITESPACE)
        .push(") AS command FROM orchestration_v2_projection_turn_items WHERE thread_id =")
        .bind(notification.thread_id.as_str())
        .push("AND run_id =")
        .bind(run_id.as_str())
        .push("AND ordinal <")
        .integer(notification.ordinal)
        .push("AND type = 'command_execution' AND provider_thread_id IS")
        .bind_optional(
            notification
                .provider_thread_id
                .as_ref()
                .map(ProviderThreadId::as_str),
        )
        .push("AND substr(ltrim(json_extract(payload_json, '$.input'),")
        .bind(TRIM_WHITESPACE)
        .push("), 1, length(")
        .bind(prefix)
        .push(")) =")
        .bind(prefix)
        .push("LIMIT 2");
    let mut commands = sql.column::<String>(conn)?;
    Ok((commands.len() == 1).then(|| commands.swap_remove(0)))
}

pub(crate) fn pattern(source: &str) -> Regex {
    Regex::new(source).expect("the patterns in this file are valid")
}

/// `commandNotificationLabel` and `truncatedCommandNotificationPrefix`
/// (`packages/shared/src/toolActivity.ts:8-28`).
fn truncated_command_prefix(notification: &NotificationItem) -> Option<String> {
    static LABEL: LazyLock<Regex> = LazyLock::new(|| {
        pattern(
            "^Command \"([^\n\r\u{2028}\u{2029}]+)\" (?:finished|failed|was stopped|updated)(?: \\(exit -?[0-9]+\\))?$",
        )
    });
    static SEVERAL: LazyLock<Regex> = LazyLock::new(|| {
        pattern(
            r#""(?: (?:finished|failed|was stopped|updated))?(?: \(exit -?[0-9]+\))?(?: and command "|, command(?: "|(?: (?:finished|failed|was stopped|updated))?(?: \(exit -?[0-9]+\))? and command "))"#,
        )
    });
    // Upstream's `command` source, which the contracts read and write in its
    // older spelling.
    if !matches!(
        notification.source,
        NotificationSource::BackgroundCommand(_)
    ) {
        return None;
    }
    let command = LABEL
        .captures(notification.summary.as_str())?
        .get(1)?
        .as_str();
    if SEVERAL.is_match(command) {
        return None;
    }
    let cut = command.strip_suffix('…')?;
    (!cut.is_empty()).then(|| cut.to_owned())
}

pub(crate) fn next_turn_item_ordinal(
    conn: &Connection,
    thread_id: &ThreadId,
) -> Result<u64, Failure> {
    let mut sql = Sql::new(
        "SELECT COALESCE(MAX(ordinal), 0) + 1 FROM orchestration_v2_projection_turn_items
        WHERE thread_id =",
    );
    sql.bind(thread_id.as_str());
    let next = sql.column::<i64>(conn)?.first().copied();
    Ok(next.and_then(|next| u64::try_from(next).ok()).unwrap_or(1))
}

pub(crate) fn app_owned_task_thread(
    conn: &Connection,
    task_id: &NodeId,
) -> Result<Option<ThreadId>, Failure> {
    let mut sql = Sql::new(
        "SELECT thread_id FROM orchestration_v2_projection_subagents WHERE origin = 'app_owned'
        AND subagent_id =",
    );
    sql.bind(task_id.as_str()).push("LIMIT 1");
    let owner = sql.column::<String>(conn)?.into_iter().next();
    owner.map(to_thread_id).transpose()
}

/// The condition is spelled as in the index of migration 167, or the index is
/// not used.
const OPEN_REMOTE_TASKS: &str =
    "SELECT thread_id, subagent_id FROM orchestration_v2_projection_subagents
  INDEXED BY orchestration_v2_projection_subagents_remote_idx
WHERE origin = 'app_owned' AND child_thread_id IS NULL
  AND json_valid(payload_json) AND json_type(payload_json, '$.remoteChild') = 'object'
  AND (
  json_type(payload_json, '$.result') = 'null'
  OR (
    json_extract(payload_json, '$.status') IN ('cancelled', 'interrupted')
    AND json_type(payload_json, '$.remoteChild.stoppedThere') IS NOT 'true'
  )
  OR json_type(payload_json, '$.remoteChild.stoppedThere') = 'false'
) = 1";

pub(crate) fn open_remote_tasks(conn: &Connection) -> Result<Vec<(ThreadId, NodeId)>, Failure> {
    let mut statement = conn.prepare_cached(OPEN_REMOTE_TASKS)?;
    let rows = statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
    let rows = rows.collect::<Result<Vec<(String, String)>, _>>()?;
    let task = |(thread, task)| {
        let task = NodeId::new(task).map_err(|error| {
            Failure::Read(ReadError::Failed {
                cause: cause(error),
            })
        })?;
        Ok((to_thread_id(thread)?, task))
    };
    rows.into_iter().map(task).collect()
}

fn to_thread_id(id: String) -> Result<ThreadId, Failure> {
    ThreadId::new(id).map_err(|error| {
        Failure::Read(ReadError::Failed {
            cause: cause(error),
        })
    })
}

pub(crate) fn group_members(conn: &Connection, group_id: &str) -> Result<Vec<ThreadId>, Failure> {
    let mut sql = Sql::new(
        "SELECT thread_id FROM orchestration_v2_projection_threads
        WHERE deleted_at IS NULL AND archived_at IS NULL
          AND json_extract(payload_json, '$.settledAt') IS NULL
          AND json_extract(payload_json, '$.settledOverride') IS NOT 'settled'
          AND json_extract(payload_json, '$.group.id') =",
    );
    sql.bind(group_id)
        .push("ORDER BY updated_at ASC, thread_id ASC");
    sql.column::<String>(conn)?
        .into_iter()
        .map(to_thread_id)
        .collect()
}

pub(crate) fn app_owned_children(
    conn: &Connection,
    thread_id: &ThreadId,
) -> Result<Vec<ThreadId>, Failure> {
    let mut sql = Sql::new(
        "SELECT child_thread_id FROM orchestration_v2_projection_subagents WHERE thread_id =",
    );
    sql.bind(thread_id.as_str()).push(
        "AND origin = 'app_owned' AND child_thread_id IS NOT NULL
        ORDER BY COALESCE(started_at, ''), subagent_id ASC",
    );
    let mut seen = std::collections::HashSet::new();
    sql.column::<String>(conn)?
        .into_iter()
        .filter(|id| seen.insert(id.clone()))
        .map(to_thread_id)
        .collect()
}

/// `hasUnsettledCheckpointCapture` (`EffectOutbox.ts:605-624`).
pub(crate) fn has_unsettled_capture(
    conn: &Connection,
    thread_id: &ThreadId,
) -> Result<bool, Failure> {
    let mut sql = Sql::new("SELECT 1 FROM orchestration_v2_effect_outbox WHERE thread_id =");
    sql.bind(thread_id.as_str()).push(
        "AND status IN ('pending', 'running') AND effect_type = 'checkpoint.capture' LIMIT 1",
    );
    Ok(!sql.column::<i64>(conn)?.is_empty())
}
