-- `McpAppModelContext.forThread`, as upstream has it; ?1 is the thread.
WITH boundary AS (
  SELECT COALESCE(MAX(b.ordinal), 0) AS min_ordinal
  FROM orchestration_v2_projection_runs AS b
  -- Spelled as orchestration_v2_projection_runs_fresh_context_idx so it reads only /clear runs.
  WHERE b.thread_id = ?1
    AND json_valid(b.payload_json)
    AND json_extract(b.payload_json, '$.freshContext') = 1
    AND b.status NOT IN ('queued', 'rolled_back')
    AND NOT (
      b.status = 'cancelled'
      AND json_extract(b.payload_json, '$.startedAt') IS NULL
      AND json_extract(b.payload_json, '$.restartContinuationOfRunId') IS NULL
    )
    -- Mirrors isScheduledFreshRun: the run's first prompt, else its userMessageId's row. Older SQLite
    -- (Node 22 ships 3.51) rejects an outer column in a subquery's ORDER BY, so the lookups are separate.
    AND (
      CASE
        WHEN EXISTS (
          SELECT 1
          FROM orchestration_v2_projection_turn_items AS own
            INDEXED BY orchestration_v2_projection_turn_items_run_ordinal_idx
          WHERE own.thread_id = b.thread_id
            AND own.type = 'user_message'
            AND own.run_id = b.run_id
        )
        THEN (
          SELECT json_extract(ti.payload_json, '$.scheduledTaskId')
          FROM orchestration_v2_projection_turn_items AS ti
          WHERE ti.thread_id = b.thread_id
            AND ti.type = 'user_message'
            AND ti.run_id = b.run_id
          ORDER BY ti.ordinal
          LIMIT 1
        )
        ELSE (
          SELECT json_extract(ti.payload_json, '$.scheduledTaskId')
          FROM orchestration_v2_projection_turn_items AS ti
            INDEXED BY orchestration_v2_projection_turn_items_message_ordinal_idx
          WHERE ti.thread_id = b.thread_id
            AND ti.type = 'user_message'
            AND ti.type IN ('user_message', 'assistant_message')
            AND json_valid(ti.payload_json)
            AND json_extract(ti.payload_json, '$.messageId') = json_extract(b.payload_json, '$.userMessageId')
          ORDER BY ti.ordinal
          LIMIT 1
        )
      END
    ) IS NULL
)
SELECT context.item_id AS "itemId", context.server, context.tool, context.text,
  context.updated_at AS "updatedAt"
FROM mcp_app_model_context AS context
CROSS JOIN boundary
JOIN orchestration_v2_projection_turn_items AS item
  ON item.turn_item_id = context.item_id
LEFT JOIN orchestration_v2_projection_runs AS run
  ON run.run_id = item.run_id
WHERE context.thread_id = ?1
  AND (
    run.status IS NULL
    OR run.status <> 'rolled_back'
    OR run.thread_id <> context.thread_id
  )
  AND (
    boundary.min_ordinal = 0
    OR (run.thread_id = context.thread_id AND run.ordinal >= boundary.min_ordinal)
  )
ORDER BY context.updated_at, context.item_id
