-- `hasActiveWork` of upstream's `background/KeepAwake.ts`, on the same partial
-- indexes. A payload that is not JSON must not stop it.
SELECT (
  EXISTS (
    SELECT 1 FROM orchestration_v2_projection_runs
      INDEXED BY orchestration_v2_projection_runs_recovery_idx
    -- SQLite picks a partial index only with the index's own WHERE term.
    WHERE status IN ('queued', 'preparing', 'starting', 'running', 'waiting')
      AND status IN ('preparing', 'starting', 'running')
  )
  -- Background work that a thread's completion waits for.
  OR EXISTS (
    SELECT 1 FROM orchestration_v2_projection_provider_threads AS provider_thread
      INDEXED BY orchestration_v2_projection_provider_threads_pending_tasks_idx
    WHERE (CASE WHEN json_valid(provider_thread.payload_json)
           THEN json_array_length(provider_thread.payload_json, '$.pendingBackgroundTasks') > 0
           ELSE 0 END)
      -- Recovery skips deleted threads, so their pending tasks stay for ever.
      AND NOT EXISTS (
        SELECT 1 FROM orchestration_v2_projection_threads AS owner
        WHERE owner.thread_id = provider_thread.thread_id AND owner.deleted_at IS NOT NULL
      )
      AND EXISTS (
        SELECT 1 FROM json_each(
          CASE WHEN json_valid(provider_thread.payload_json)
          THEN provider_thread.payload_json ELSE '{}' END,
          '$.pendingBackgroundTasks'
        ) AS task
        WHERE json_extract(task.value, '$.awaited') = 1
          OR json_extract(task.value, '$.kind') IN ('subagent', 'background_task')
      )
  )
  -- A watched pull request whose checks run, or are unanswered after a push.
  OR EXISTS (
    SELECT 1 FROM orchestration_v2_projection_threads AS thread
      INDEXED BY orchestration_v2_projection_threads_pull_request_watch_idx
    WHERE deleted_at IS NULL AND archived_at IS NULL
      AND (instr(payload_json, '"watch"') > 0 OR instr(payload_json, char(92) || 'u00') > 0)
      AND (CASE WHEN json_valid(thread.payload_json)
           THEN json_type(thread.payload_json, '$.pullRequests[0]')
           END) IS NOT NULL
      AND EXISTS (
        SELECT 1 FROM json_each(
          CASE WHEN json_valid(thread.payload_json) THEN thread.payload_json ELSE '{}' END,
          '$.pullRequests'
        ) AS link
        WHERE json_type(link.value, '$.watch') = 'object'
          AND json_extract(link.value, '$.source') IS NOT 'stack-dismissed'
          AND IFNULL(json_extract(link.value, '$.watch.checksPending'), 1) = 1
      )
  )
) AS active
