//! The threads startup recovery has to look at
//! (`getRecoveryThreadIds("runtime")`, `ProjectionStore.ts:7212-7461`).

use talia_kernel::{ReadError, cause};
use talia_model::*;
use talia_store::rusqlite::Connection;

use crate::error::Failure;
use crate::query::Sql;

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
    Sql::new(RUNTIME)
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
