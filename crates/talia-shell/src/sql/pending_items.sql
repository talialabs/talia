-- Upstream's statement, written by upstream/make-fixtures.mjs.
-- ? "[\"t-new\",\"t-running\",\"t-stopping\"
-- ? "[\"t-new\",\"t-running\",\"t-stopping\"
-- ? "[\"run:t-running:1\",\"run:t-stopping:1
SELECT i.thread_id, i.payload_json, p.provider_instance_id AS owning_provider_instance_id,
        0 AS owed_delivery
      FROM orchestration_v2_projection_turn_items i
        INDEXED BY orchestration_v2_projection_turn_items_shell_pending_idx
      LEFT JOIN orchestration_v2_projection_provider_threads p
        ON p.provider_thread_id = i.provider_thread_id
      LEFT JOIN orchestration_v2_projection_runs r
        ON r.run_id = i.run_id
      WHERE i.type IN ('command_execution', 'dynamic_tool', 'subagent')
        AND i.status NOT IN ('completed', 'interrupted', 'failed', 'cancelled')
        AND (i.run_id IS NULL OR r.status <> 'rolled_back')
        AND i.thread_id IN (SELECT value FROM json_each(?))
      -- A finished delegate's result commits before its wake run exists, and a delivery run ends
      -- before the next delivery is claimed, so an owed task holds the parent while its open
      -- cohort has a delivery reserved. Without an owning instance it holds completion, not
      -- caller access.
      UNION ALL
      SELECT i.thread_id, json_set(i.payload_json, '$.status', 'waiting') AS payload_json,
        NULL AS owning_provider_instance_id,
        1 AS owed_delivery
      -- Pinned: without stats the planner walks every turn item of the thread instead.
      FROM orchestration_v2_projection_subagents task
        INDEXED BY orchestration_v2_projection_subagents_settled_idx
      CROSS JOIN orchestration_v2_projection_runs r ON r.run_id = task.run_id
      CROSS JOIN orchestration_v2_projection_turn_items i
        INDEXED BY orchestration_v2_projection_turn_items_node_ordinal_idx
        ON i.node_id = task.subagent_id AND i.thread_id = task.thread_id AND i.type = 'subagent'
      WHERE task.status IN ('completed', 'interrupted', 'failed', 'cancelled')
        AND r.status <> 'rolled_back'
        AND task.completion_delivery_state IN ('claimed', 'pending')
        AND task.origin = 'app_owned'
        AND task.thread_id IN (SELECT value FROM json_each(?))
        AND i.status IN ('completed', 'interrupted', 'failed', 'cancelled')
        AND json_extract(r.payload_json, '$.delegatedCompletion.disposition') = 'open'
        AND json_extract(r.payload_json, '$.delegatedCompletion.delivery.messageId') IS NOT NULL

        -- Preserve the pending-item partial index; read other work only from running runs.
        -- The run lookup supplies thread_id so live items seek active_run_idx instead of
        -- walking every settled item of the run. Its status IN term must match the index exactly.
        UNION ALL
        SELECT i.thread_id, i.payload_json, NULL AS owning_provider_instance_id,
          0 AS owed_delivery
        FROM (SELECT DISTINCT value FROM json_each(?)) active
        CROSS JOIN orchestration_v2_projection_runs active_run ON active_run.run_id = active.value
        CROSS JOIN orchestration_v2_projection_turn_items i
          INDEXED BY orchestration_v2_projection_turn_items_active_run_idx
          ON i.thread_id = active_run.thread_id AND i.run_id = active_run.run_id
        WHERE i.status IN ('pending', 'running', 'waiting')
          AND i.type IN ('file_change', 'file_search', 'web_search', 'compaction')
          AND i.status IN ('running', 'waiting')
