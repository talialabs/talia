//! What startup recovery looks at: the threads with something left open
//! (`getRecoveryThreadIds("runtime")`, `ProjectionStore.ts:7212-7461`) and
//! each one's open records (`getRuntimeRecoveryProjection`, `8182-8552`).

use serde::de::DeserializeOwned;
use talia_json::utf16::to_well_formed;
use talia_kernel::{ReadError, cause};
use talia_model::*;
use talia_store::Query;
use talia_store::rusqlite::Connection;

use crate::error::Failure;
use crate::query::{Payload, Sql};
use crate::records;

/// `KeepAwake.hasProviderWork`: a run that is not over, or a background task
/// that a thread waits for.
const PROVIDER_WORK: &str = "
SELECT
  EXISTS (
    SELECT 1 FROM orchestration_v2_projection_runs
    WHERE status IN ('queued', 'preparing', 'starting', 'running', 'waiting')
  )
  OR EXISTS (
    SELECT 1 FROM orchestration_v2_projection_provider_threads AS provider_thread
      INDEXED BY orchestration_v2_projection_provider_threads_pending_tasks_idx
    WHERE
      (CASE WHEN json_valid(provider_thread.payload_json)
        THEN json_array_length(provider_thread.payload_json, '$.pendingBackgroundTasks') > 0
        ELSE 0 END)
      AND NOT EXISTS (
        SELECT 1 FROM orchestration_v2_projection_threads AS owner
        WHERE owner.thread_id = provider_thread.thread_id AND owner.deleted_at IS NOT NULL
      )
      AND EXISTS (
        SELECT 1
        FROM json_each(
          CASE WHEN json_valid(provider_thread.payload_json)
            THEN provider_thread.payload_json ELSE '{}' END,
          '$.pendingBackgroundTasks'
        ) AS task
        WHERE json_extract(task.value, '$.awaited') = 1
          OR json_extract(task.value, '$.kind') IN ('subagent', 'background_task')
      )
  ) AS active";

pub(crate) fn has_provider_work(db: &Connection) -> Result<bool, Failure> {
    Ok(db.query_row(PROVIDER_WORK, [], |row| row.get(0))?)
}

/// Anything a server process left open: a run that is not over, a pending
/// request or effect, a session or provider thread that was live, or work of a
/// provider-native subagent. Deleted threads are left alone.
const RUNTIME: &str = "
WITH pending_provider_threads AS MATERIALIZED (
  -- An OR here parses every idle thread's payload. Collect rowids from the two
  -- indexes so SQLite reads each matching provider thread once, in table order.
  SELECT provider_thread_id, thread_id, owner_node_id
  FROM orchestration_v2_projection_provider_threads
  WHERE rowid IN (
    SELECT rowid FROM orchestration_v2_projection_provider_threads
      INDEXED BY orchestration_v2_projection_provider_threads_instance_status_idx
    WHERE status = 'active'
    UNION ALL
    SELECT rowid FROM orchestration_v2_projection_provider_threads
      INDEXED BY orchestration_v2_projection_provider_threads_pending_tasks_idx
    WHERE CASE WHEN json_valid(payload_json)
      THEN json_array_length(payload_json, '$.pendingBackgroundTasks') > 0
      ELSE 0 END
  )
),
pending_sessions AS MATERIALIZED (
  SELECT provider_session_id, thread_id, status
  FROM orchestration_v2_projection_provider_sessions
  WHERE rowid IN (
    SELECT rowid FROM orchestration_v2_projection_provider_sessions
      INDEXED BY orchestration_v2_projection_provider_sessions_instance_status_idx
    WHERE status <> 'stopped'
  )
    AND (status <> 'error' OR CASE WHEN json_valid(payload_json)
      THEN json_array_length(payload_json, '$.extensionStatuses') > 0
      ELSE 0 END)
)
SELECT thread_id FROM orchestration_v2_projection_threads
WHERE deleted_at IS NULL
  AND thread_id IN (
    SELECT thread_id FROM (
      SELECT thread_id, status, payload_json FROM orchestration_v2_projection_runs
        INDEXED BY orchestration_v2_projection_runs_recovery_idx
      WHERE status IN ('queued', 'preparing', 'starting', 'running', 'waiting')
    )
    -- A held queue already went through recovery.
    WHERE status <> 'queued' OR CASE WHEN json_valid(payload_json)
      THEN json_extract(payload_json, '$.queueHeld') IS NOT 1
      ELSE 1 END
    UNION ALL
    SELECT thread_id FROM orchestration_v2_projection_runtime_requests
    WHERE status = 'pending'
    UNION ALL
    -- One bound thread stops the session. The other queries pick up bound
    -- threads with work and leave idle siblings alone.
    SELECT (
      SELECT bindings.thread_id
      FROM orchestration_v2_projection_provider_session_bindings AS bindings
      JOIN orchestration_v2_projection_threads AS threads
        ON threads.thread_id = bindings.thread_id
      WHERE bindings.provider_session_id = sessions.provider_session_id
        AND threads.deleted_at IS NULL
      ORDER BY bindings.thread_id LIMIT 1
    )
    FROM pending_sessions AS sessions
    UNION ALL
    -- A detach drops the binding but keeps the session's status.
    SELECT sessions.thread_id
    FROM pending_sessions AS sessions
    WHERE sessions.status <> 'error'
      AND sessions.thread_id IS NOT NULL
      AND NOT EXISTS (
        SELECT 1 FROM orchestration_v2_projection_provider_session_bindings AS bindings
        WHERE bindings.provider_session_id = sessions.provider_session_id
      )
    UNION ALL
    SELECT thread_id FROM pending_provider_threads
    UNION ALL
    SELECT nodes.thread_id FROM pending_provider_threads
    CROSS JOIN orchestration_v2_projection_nodes AS nodes
      ON nodes.node_id = pending_provider_threads.owner_node_id
    UNION ALL
    SELECT subagents.thread_id FROM pending_provider_threads
    CROSS JOIN orchestration_v2_projection_subagents AS subagents
      INDEXED BY orchestration_v2_projection_subagents_provider_thread_idx
      ON subagents.provider_thread_id = pending_provider_threads.provider_thread_id
    -- A delegated task's provider thread belongs to its child thread.
    WHERE subagents.origin = 'provider_native'
    UNION ALL
    -- Check child membership once per live thread before reading its root nodes.
    SELECT live.thread_id FROM (
      SELECT DISTINCT thread_id FROM orchestration_v2_projection_nodes
        INDEXED BY orchestration_v2_projection_nodes_live_idx
      WHERE status IN ('pending', 'starting', 'running', 'waiting')
    ) AS live
    WHERE EXISTS (
      SELECT 1 FROM orchestration_v2_projection_subagents AS task
      WHERE task.child_thread_id = live.thread_id
    )
      AND EXISTS (
        SELECT 1 FROM orchestration_v2_projection_nodes AS node
          INDEXED BY orchestration_v2_projection_nodes_live_idx
        WHERE node.thread_id = live.thread_id
          AND node.status IN ('pending', 'starting', 'running', 'waiting')
          AND node.run_id IS NULL
          AND node.kind = 'root_turn'
      )
    UNION ALL
    -- No native subagent outlives the provider process that ran it.
    SELECT thread_id FROM orchestration_v2_projection_subagents
      INDEXED BY orchestration_v2_projection_subagents_settled_idx
    WHERE origin = 'provider_native'
      AND status IN ('pending', 'running', 'waiting')
    UNION ALL
    SELECT item.thread_id FROM orchestration_v2_projection_turn_items AS item
    WHERE NOT EXISTS (
        SELECT 1 FROM orchestration_v2_projection_runs AS run
        WHERE run.run_id = item.run_id AND run.status = 'rolled_back'
      )
      AND type IN ('command_execution', 'dynamic_tool', 'subagent')
      AND status IN ('pending', 'running', 'waiting')
    UNION ALL
    SELECT thread_id FROM orchestration_v2_effect_outbox
    WHERE status IN ('pending', 'running')
  )
ORDER BY updated_at ASC, thread_id ASC";

pub(crate) fn threads_to_recover(conn: &Connection) -> Result<Vec<ThreadId>, Failure> {
    thread_ids(conn, RUNTIME)
}

/// `getRecoveryThreadIds("unread-steers")`.
const UNREAD_STEERS: &str = "
SELECT thread_id FROM orchestration_v2_projection_threads
WHERE deleted_at IS NULL
  AND thread_id IN (
    SELECT item.thread_id
    FROM orchestration_v2_projection_turn_items AS item
      INDEXED BY orchestration_v2_projection_turn_items_thread_type_idx
    JOIN orchestration_v2_projection_runs AS run ON run.run_id = item.run_id
    WHERE item.thread_id IN (
      -- Probe once per thread. A todo list can stay running after its run ends.
      SELECT DISTINCT thread_id FROM orchestration_v2_projection_turn_items
        INDEXED BY orchestration_v2_projection_turn_items_active_run_idx
      WHERE status IN ('pending', 'running', 'waiting')
    )
      AND item.type IN ('user_message', 'notification') AND item.status = 'pending'
      AND run.status IN ('completed', 'interrupted', 'failed', 'cancelled')
      AND CASE WHEN json_valid(item.payload_json)
        THEN (item.type = 'user_message'
            AND json_extract(item.payload_json, '$.inputIntent') IN ('steer', 'promoted_queued_to_steer'))
          OR (item.type = 'notification'
            AND json_extract(item.payload_json, '$.source.kind') = 'system'
            AND json_extract(item.payload_json, '$.source.launchedThreadId') IS NOT NULL)
        ELSE 0 END
  )
ORDER BY updated_at ASC, thread_id ASC";

pub(crate) fn threads_with_unread_steers(conn: &Connection) -> Result<Vec<ThreadId>, Failure> {
    thread_ids(conn, UNREAD_STEERS)
}

/// `getRecoveryThreadIds("subagent-results")`.
const UNSENT_RESULTS: &str = "
SELECT thread_id FROM orchestration_v2_projection_threads
WHERE deleted_at IS NULL
  AND thread_id IN (
    SELECT child.thread_id FROM orchestration_v2_projection_threads AS child
      INDEXED BY orchestration_v2_projection_threads_subagent_result_idx
    WHERE CASE WHEN json_valid(child.payload_json) THEN
      json_extract(child.payload_json, '$.lineage.relationshipToParent') = 'subagent'
      AND json_extract(child.payload_json, '$.lineage.parentThreadId') IS NOT NULL
      AND json_extract(child.payload_json, '$.forkedFrom.type') = 'node'
      ELSE 0 END
      -- A follow-up can still need a result after the first task's.
      AND (EXISTS (
        SELECT 1 FROM orchestration_v2_projection_runs AS requested
          INDEXED BY orchestration_v2_projection_runs_delegated_task_idx
        JOIN orchestration_v2_projection_subagents AS task
          ON task.subagent_id = json_extract(requested.payload_json, '$.delegatedTaskId')
        WHERE requested.thread_id = child.thread_id
          AND json_valid(requested.payload_json)
          AND json_extract(requested.payload_json, '$.delegatedTaskId') IS NOT NULL
          AND requested.status IN ('completed', 'interrupted', 'failed', 'cancelled', 'rolled_back')
          AND task.child_thread_id = child.thread_id
          AND json_extract(task.payload_json, '$.origin') = 'app_owned'
          AND json_extract(task.payload_json, '$.result') IS NULL
      ) OR (
        NOT EXISTS (
          SELECT 1 FROM orchestration_v2_projection_context_transfers
          WHERE source_thread_id = child.thread_id
            AND target_thread_id = json_extract(child.payload_json, '$.lineage.parentThreadId')
            AND type = 'subagent_result'
        )
        AND (SELECT status FROM orchestration_v2_projection_runs
             WHERE thread_id = child.thread_id
               AND NOT (status = 'queued' AND json_extract(payload_json, '$.queueHeld') IS 1)
             ORDER BY ordinal DESC LIMIT 1
        ) IN ('completed', 'interrupted', 'failed', 'cancelled', 'rolled_back')
      ))
  )
ORDER BY updated_at ASC, thread_id ASC";

pub(crate) fn threads_with_unsent_results(conn: &Connection) -> Result<Vec<ThreadId>, Failure> {
    thread_ids(conn, UNSENT_RESULTS)
}

/// `getRecoveryThreadIds("delegated-completions")`.
const OPEN_WAKES: &str = "
SELECT thread_id FROM orchestration_v2_projection_threads
WHERE deleted_at IS NULL
  AND thread_id IN (
    SELECT thread_id FROM orchestration_v2_projection_runs
    WHERE CASE WHEN json_valid(payload_json)
      THEN json_type(payload_json, '$.delegatedCompletion.delivery') = 'object'
      ELSE 0 END
  )
ORDER BY updated_at ASC, thread_id ASC";

pub(crate) fn threads_with_open_wakes(conn: &Connection) -> Result<Vec<ThreadId>, Failure> {
    thread_ids(conn, OPEN_WAKES)
}

fn thread_ids(conn: &Connection, sql: &str) -> Result<Vec<ThreadId>, Failure> {
    Sql::new(sql)
        .column::<String>(conn)?
        .into_iter()
        .map(|id| {
            ThreadId::new(id).map_err(|error| {
                ReadError::Failed {
                    cause: cause(error),
                }
                .into()
            })
        })
        .collect()
}

/// The open runs, the latest one, the ones with open tool work, and for each
/// provider thread with lost background work the run that ended last. A run
/// that never started owns no work.
const RUNS: &str = "
SELECT payload_json FROM orchestration_v2_projection_runs AS run
WHERE run.rowid IN (
  SELECT rowid FROM orchestration_v2_projection_runs
    INDEXED BY orchestration_v2_projection_runs_recovery_idx
  WHERE thread_id = ?1
    AND status IN ('queued', 'preparing', 'starting', 'running', 'waiting')
  UNION
  SELECT rowid FROM (
    SELECT latest.rowid FROM orchestration_v2_projection_runs AS latest
    WHERE latest.thread_id = ?1
    ORDER BY latest.ordinal DESC LIMIT 1
  )
  UNION
  -- Owners used before a handoff too. An unfinished run is read above and may
  -- prove never started.
  SELECT (
    SELECT ended.rowid FROM orchestration_v2_projection_runs AS ended
    WHERE ended.thread_id = ?1
      AND ended.provider_thread_id = roster.provider_thread_id
      AND ended.status NOT IN (
        'queued', 'preparing', 'starting', 'running', 'waiting', 'rolled_back'
      )
      AND NOT (
        json_type(ended.payload_json, '$.startedAt') = 'null'
        AND json_type(ended.payload_json, '$.restartContinuationOfRunId') IS NULL
      )
    ORDER BY ended.completed_at IS NULL DESC, ended.completed_at DESC,
      ended.ordinal DESC
    LIMIT 1
  )
  FROM orchestration_v2_projection_provider_threads AS roster
  WHERE roster.thread_id = ?1
    AND CASE WHEN json_valid(roster.payload_json)
      THEN json_array_length(roster.payload_json, '$.pendingBackgroundTasks') > 0
      ELSE 0 END
  UNION
  SELECT matched.rowid
  FROM orchestration_v2_projection_turn_items AS item
    INDEXED BY orchestration_v2_projection_turn_items_recovery_idx
  CROSS JOIN orchestration_v2_projection_runs AS matched
    ON matched.run_id = item.run_id
  WHERE item.thread_id = ?1
    AND item.type IN ('command_execution', 'dynamic_tool', 'subagent')
    AND item.status IN ('pending', 'running', 'waiting')
    AND item.run_id IS NOT NULL
    AND matched.thread_id = ?1
)
ORDER BY run.ordinal ASC";

const ATTEMPTS: &str = "
SELECT attempt.payload_json
FROM orchestration_v2_projection_run_attempts AS attempt
WHERE attempt.thread_id = ?1
  AND attempt.run_id IN (
    SELECT run_id FROM orchestration_v2_projection_runs
    WHERE thread_id = ?1
      AND status IN ('queued', 'preparing', 'starting', 'running', 'waiting')
  )
ORDER BY attempt.run_id ASC, attempt.attempt_ordinal ASC";

const NODES: &str = "
SELECT node.payload_json FROM orchestration_v2_projection_nodes AS node
  INDEXED BY orchestration_v2_projection_nodes_live_idx
WHERE node.thread_id = ?1
  AND node.status IN ('pending', 'starting', 'running', 'waiting')
  AND (
    (node.run_id IS NULL AND node.kind = 'root_turn')
    OR node.node_id IN (
      SELECT node_id FROM orchestration_v2_projection_runtime_requests
      WHERE thread_id = ?1 AND status = 'pending' AND kind = 'user_input'
    )
    OR node.run_id IN (
      SELECT run_id FROM orchestration_v2_projection_runs
      WHERE thread_id = ?1
        AND status IN ('queued', 'preparing', 'starting', 'running', 'waiting')
    )
    OR node.node_id IN (
      SELECT item.node_id FROM orchestration_v2_projection_turn_items AS item
      WHERE item.thread_id = ?1
        AND item.type IN ('command_execution', 'dynamic_tool', 'subagent')
        AND item.status IN ('pending', 'running', 'waiting')
    )
    OR node.node_id IN (
      SELECT json_extract(item.payload_json, '$.subagentId')
      FROM orchestration_v2_projection_turn_items AS item
      WHERE item.thread_id = ?1 AND item.type = 'subagent'
        AND item.status IN ('pending', 'running', 'waiting')
    )
    OR node.node_id IN (
      SELECT subagent_id FROM orchestration_v2_projection_subagents
      WHERE thread_id = ?1 AND origin = 'provider_native'
        AND status IN ('pending', 'running', 'waiting')
    )
  )
ORDER BY COALESCE(node.started_at, ''), node.node_id ASC";

const SUBAGENTS: &str = "
SELECT subagent.payload_json FROM orchestration_v2_projection_subagents AS subagent
WHERE subagent.rowid IN (
  SELECT rowid FROM orchestration_v2_projection_subagents
    INDEXED BY orchestration_v2_projection_subagents_settled_idx
  WHERE thread_id = ?1
    AND status IN ('pending', 'starting', 'running', 'waiting')
  UNION ALL
  SELECT rowid FROM orchestration_v2_projection_subagents
    INDEXED BY orchestration_v2_projection_subagents_settled_idx
  WHERE thread_id = ?1
    AND status = 'idle'
    AND json_extract(payload_json, '$.parked') = 1
)
  AND (
    subagent.origin = 'provider_native'
    OR subagent.run_id IN (
      SELECT run_id FROM orchestration_v2_projection_runs
      WHERE thread_id = ?1
        AND status IN ('queued', 'preparing', 'starting', 'running', 'waiting')
    )
    OR subagent.subagent_id IN (
      SELECT json_extract(item.payload_json, '$.subagentId')
      FROM orchestration_v2_projection_turn_items AS item
      WHERE item.thread_id = ?1 AND item.type = 'subagent'
        AND item.status IN ('pending', 'running', 'waiting')
    )
  )
ORDER BY COALESCE(subagent.started_at, ''), subagent.subagent_id ASC";

const PROVIDER_SESSIONS: &str = "
SELECT session.payload_json
FROM orchestration_v2_projection_provider_sessions AS session
WHERE (
    session.provider_session_id IN (
      SELECT binding.provider_session_id
      FROM orchestration_v2_projection_provider_session_bindings AS binding
      WHERE binding.thread_id = ?1
    )
    AND (
      session.status NOT IN ('stopped', 'error')
      OR (session.status = 'error' AND CASE WHEN json_valid(session.payload_json)
        THEN json_array_length(session.payload_json, '$.extensionStatuses') > 0
        ELSE 0 END)
      OR session.provider_session_id IN (
        SELECT provider_thread.provider_session_id
        FROM orchestration_v2_projection_provider_threads AS provider_thread
        WHERE provider_thread.provider_thread_id IN (
          SELECT run.provider_thread_id
          FROM orchestration_v2_projection_runs AS run
          WHERE run.thread_id = ?1
            AND run.status IN ('queued', 'preparing', 'starting', 'running', 'waiting')
        )
      )
    )
  )
  -- This thread detached it, which keeps its status. Its process did not
  -- outlive the server either, so recovery stops it.
  OR (
    session.thread_id = ?1
    AND session.status NOT IN ('stopped', 'error')
    AND NOT EXISTS (
      SELECT 1 FROM orchestration_v2_projection_provider_session_bindings AS binding
      WHERE binding.provider_session_id = session.provider_session_id
    )
  )
ORDER BY session.updated_at ASC, session.provider_session_id ASC";

const PROVIDER_THREADS: &str = "
SELECT provider_thread.payload_json
FROM orchestration_v2_projection_provider_threads AS provider_thread
WHERE provider_thread.provider_thread_id IN (
    SELECT provider_thread_id FROM orchestration_v2_projection_provider_threads
    WHERE thread_id = ?1
    UNION
    -- Start with non-null owners; a thread can have a large settled node
    -- history.
    SELECT owned.provider_thread_id
    FROM orchestration_v2_projection_provider_threads AS owned
      INDEXED BY orchestration_v2_projection_provider_threads_owner_idx
    CROSS JOIN orchestration_v2_projection_nodes AS owner
      ON owner.node_id = owned.owner_node_id
    WHERE owned.owner_node_id IS NOT NULL AND owner.thread_id = ?1
    UNION
    SELECT provider_thread_id FROM orchestration_v2_projection_subagents
    WHERE thread_id = ?1 AND provider_thread_id IS NOT NULL
      AND origin = 'provider_native'
  )
  AND (
    provider_thread.status = 'active'
    OR CASE WHEN json_valid(provider_thread.payload_json)
      THEN json_array_length(provider_thread.payload_json, '$.pendingBackgroundTasks') > 0
      ELSE 0 END
    OR provider_thread.provider_thread_id IN (
      SELECT run.provider_thread_id FROM orchestration_v2_projection_runs AS run
      WHERE run.thread_id = ?1
        AND run.status IN ('queued', 'preparing', 'starting', 'running', 'waiting')
    )
    OR provider_thread.provider_thread_id IN (
      SELECT item.provider_thread_id
      FROM orchestration_v2_projection_turn_items AS item
      WHERE item.thread_id = ?1
        AND item.status IN ('pending', 'running', 'waiting')
    )
    -- A native subagent's item names its own provider thread; the run that
    -- waits on it (see awaitingProviderThreadId) is woken.
    OR provider_thread.provider_thread_id IN (
      SELECT run.provider_thread_id
      FROM orchestration_v2_projection_turn_items AS item
      JOIN orchestration_v2_projection_runs AS run ON run.run_id = item.run_id
      WHERE item.thread_id = ?1
        AND item.status IN ('pending', 'running', 'waiting')
    )
  )
ORDER BY COALESCE(provider_thread.first_run_ordinal, 0), provider_thread.provider_thread_id ASC";

const PROVIDER_TURNS: &str = "
SELECT provider_turn.payload_json
FROM orchestration_v2_projection_provider_turns AS provider_turn
WHERE provider_turn.thread_id = ?1
  AND provider_turn.status IN ('pending', 'starting', 'running', 'waiting')
  AND (
    provider_turn.run_attempt_id IN (
      SELECT attempt_id FROM orchestration_v2_projection_run_attempts
      WHERE thread_id = ?1
        AND run_id IN (
          SELECT run_id FROM orchestration_v2_projection_runs
          WHERE thread_id = ?1
            AND status IN ('queued', 'preparing', 'starting', 'running', 'waiting')
        )
    )
    OR (
      provider_turn.run_attempt_id IS NULL
      AND provider_turn.node_id IN (
        SELECT node_id FROM orchestration_v2_projection_nodes
        WHERE thread_id = ?1
          AND run_id IS NULL
          AND kind = 'root_turn'
          AND status IN ('pending', 'running', 'waiting')
      )
    )
  )
ORDER BY provider_turn.provider_thread_id ASC, provider_turn.ordinal ASC";

const RUNTIME_REQUESTS: &str = "
SELECT payload_json FROM orchestration_v2_projection_runtime_requests
WHERE thread_id = ?1 AND status = 'pending'
ORDER BY created_at ASC, runtime_request_id ASC";

/// The messages still being written by an open run. CROSS JOIN keeps a thread
/// without one out of its message history.
const MESSAGES: &str = "
SELECT message.payload_json FROM orchestration_v2_projection_runs AS message_run
CROSS JOIN orchestration_v2_projection_messages AS message
  INDEXED BY orchestration_v2_projection_messages_run_idx ON message.run_id = message_run.run_id
WHERE message_run.thread_id = ?1
  AND message_run.status IN ('queued', 'preparing', 'starting', 'running', 'waiting')
  AND message.thread_id = ?1 AND message.streaming = 1
ORDER BY message.created_at ASC, message.message_id ASC";

const TURN_ITEMS: &str = "
SELECT item.payload_json FROM orchestration_v2_projection_turn_items AS item
WHERE item.thread_id = ?1
  AND item.status IN ('pending', 'running', 'waiting')
  AND (
    item.run_id IN (
      SELECT run_id FROM orchestration_v2_projection_runs
      WHERE thread_id = ?1
        AND status IN ('queued', 'preparing', 'starting', 'running', 'waiting')
    )
    OR item.type IN ('command_execution', 'dynamic_tool', 'subagent')
    OR (
      item.type = 'user_input_request'
      AND json_extract(item.payload_json, '$.requestId') IN (
        SELECT runtime_request_id FROM orchestration_v2_projection_runtime_requests
        WHERE thread_id = ?1 AND status = 'pending' AND kind = 'user_input'
      )
    )
    OR (
      item.run_id IS NULL
      AND item.node_id IN (
        SELECT node_id FROM orchestration_v2_projection_nodes
        WHERE thread_id = ?1
          AND run_id IS NULL
          AND kind = 'root_turn'
          AND status IN ('pending', 'running', 'waiting')
      )
    )
  )
ORDER BY item.ordinal ASC, item.turn_item_id ASC";

/// The records of one thread that startup recovery decides about: what is
/// still open, what runs it, and what lost background work has to be told to.
pub(crate) fn recovery_records(
    conn: &Connection,
    thread_id: &ThreadId,
) -> Result<ThreadRecords, Failure> {
    let thread =
        records::thread(conn, thread_id)?.ok_or_else(|| ReadError::NotFound(thread_id.clone()))?;
    let id = to_well_formed(thread_id.as_str());
    let id = id.as_ref();
    let mut records = ThreadRecords::of(thread);
    records.runs = of_thread(conn, id, RUNS)?;
    records.attempts = of_thread(conn, id, ATTEMPTS)?;
    records.nodes = of_thread(conn, id, NODES)?;
    records.subagents = of_thread(conn, id, SUBAGENTS)?;
    records.provider_sessions = of_thread(conn, id, PROVIDER_SESSIONS)?;
    records.provider_threads = of_thread(conn, id, PROVIDER_THREADS)?;
    records.provider_turns = of_thread(conn, id, PROVIDER_TURNS)?;
    records.runtime_requests = of_thread(conn, id, RUNTIME_REQUESTS)?;
    records.messages = of_thread(conn, id, MESSAGES)?;
    records.turn_items = of_thread(conn, id, TURN_ITEMS)?;
    Ok(records)
}

/// Every `?1` of the query is the thread.
fn of_thread<T: DeserializeOwned>(
    conn: &Connection,
    thread_id: &str,
    query: &str,
) -> Result<Vec<T>, Failure> {
    let rows = conn.all::<Payload<T>>(query, [thread_id])?;
    Ok(rows.into_iter().map(|row| row.0).collect())
}
