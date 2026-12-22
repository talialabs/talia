-- Upstream's statement, written by tests/upstream/make-fixtures.mjs.
-- ? "/compact"
-- ? "/compact"
-- ? "/compact"
-- ? "t-idle"
-- ? "/compact"
-- ? "/compact"
SELECT t.thread_id, t.payload_json,
              r.run_id AS latest_run_id,
              r.status AS latest_run_status,
              r.requested_at AS latest_run_requested_at,
              json_extract(r.payload_json, '$.startedAt') AS latest_run_started_at,
              r.completed_at AS latest_run_completed_at,
              CASE
        WHEN NOT (
          r.status = 'completed'
          AND json_extract(r.payload_json, '$.output') IS NULL
          AND EXISTS (
            SELECT 1 FROM orchestration_v2_projection_messages prompt
            WHERE prompt.message_id = json_extract(r.payload_json, '$.userMessageId')
              AND json_extract(prompt.payload_json, '$.scheduledTaskId') IS NOT NULL
          )
        ) THEN NULL
        WHEN EXISTS (
          SELECT 1 FROM orchestration_v2_projection_messages said
          WHERE said.run_id = r.run_id
            AND said.message_id <> json_extract(r.payload_json, '$.userMessageId')
            AND (
              trim(json_extract(said.payload_json, '$.text'),
        char(9, 10, 11, 12, 13, 32, 160, 5760, 8192, 8193, 8194, 8195,
          8196, 8197, 8198, 8199, 8200, 8201, 8202, 8232, 8233, 8239, 8287, 12288, 65279)
      ) <> ''
              OR coalesce(json_array_length(said.payload_json, '$.attachments'), 0) > 0
            )
        ) THEN NULL
        ELSE (
          SELECT json_group_array(json_object(
            'toolName', json_extract(shown.payload_json, '$.toolName'),
            'output', json(shown.payload_json -> '$.output')
          ))
          FROM orchestration_v2_projection_turn_items shown
          WHERE shown.run_id = r.run_id
            AND shown.inline_work_output = 1
            AND shown.type = 'dynamic_tool'
            AND shown.status = 'completed'
            AND (shown.payload_json LIKE '%sentMessage%' OR shown.payload_json LIKE '%htmlRender%')
        )
      END AS latest_run_quiet_tools_json,
              (
                SELECT message.updated_at
                FROM orchestration_v2_projection_messages message
                WHERE message.thread_id = t.thread_id AND message.role = 'user'
                  AND NOT (
        message.role = 'user'
        AND lower(trim(json_extract(message.payload_json, '$.text'),
        char(9, 10, 11, 12, 13, 32, 160, 5760, 8192, 8193, 8194, 8195,
          8196, 8197, 8198, 8199, 8200, 8201, 8202, 8232, 8233, 8239, 8287, 12288, 65279)
      )) = ?
        AND coalesce(json_array_length(message.payload_json, '$.attachments'), 0) = 0
        AND (
          json_extract(message.payload_json, '$.idleCompaction') IS NOT NULL
          OR (
            json_extract(message.payload_json, '$.createdBy') = 'agent'
            AND json_extract(message.payload_json, '$.creationSource') = 'server'
          )
        )
      )
                ORDER BY message.updated_at DESC, message.message_id DESC
                LIMIT 1
              ) AS latest_user_message_at,
              (
                SELECT message.updated_at
                FROM orchestration_v2_projection_messages message
                WHERE message.thread_id = t.thread_id AND message.role = 'user'
                  AND NOT (
        message.role = 'user'
        AND lower(trim(json_extract(message.payload_json, '$.text'),
        char(9, 10, 11, 12, 13, 32, 160, 5760, 8192, 8193, 8194, 8195,
          8196, 8197, 8198, 8199, 8200, 8201, 8202, 8232, 8233, 8239, 8287, 12288, 65279)
      )) = ?
        AND coalesce(json_array_length(message.payload_json, '$.attachments'), 0) = 0
        AND (
          json_extract(message.payload_json, '$.idleCompaction') IS NOT NULL
          OR (
            json_extract(message.payload_json, '$.createdBy') = 'agent'
            AND json_extract(message.payload_json, '$.creationSource') = 'server'
          )
        )
      )
                  AND (
                    json_extract(message.payload_json, '$.createdBy') = 'user'
                    OR (
                      json_extract(message.payload_json, '$.createdBy') = 'agent'
                      AND json_extract(message.payload_json, '$.creationSource') = 'mcp'
                    )
                  )
                ORDER BY message.updated_at DESC, message.message_id DESC
                LIMIT 1
              ) AS latest_resuming_message_at
            FROM orchestration_v2_projection_threads t
            LEFT JOIN orchestration_v2_projection_runs r ON r.run_id = (
              SELECT latest.run_id FROM orchestration_v2_projection_runs latest
              WHERE latest.thread_id = t.thread_id
                AND NOT (
        latest.status <> 'failed'
        AND EXISTS (
          SELECT 1 FROM orchestration_v2_projection_messages prompt
          WHERE prompt.message_id = json_extract(latest.payload_json, '$.userMessageId')
            AND (
        prompt.role = 'user'
        AND lower(trim(json_extract(prompt.payload_json, '$.text'),
        char(9, 10, 11, 12, 13, 32, 160, 5760, 8192, 8193, 8194, 8195,
          8196, 8197, 8198, 8199, 8200, 8201, 8202, 8232, 8233, 8239, 8287, 12288, 65279)
      )) = ?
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
          WHERE compaction.thread_id = latest.thread_id AND compaction.run_id = latest.run_id
            AND compaction.type = 'compaction'
            AND compaction.status = 'failed'
        )
      )
              ORDER BY latest.ordinal DESC, latest.run_id DESC
              LIMIT 1
            )
            WHERE t.deleted_at IS NULL AND t.thread_id = ?
              AND t.archived_at IS NULL
              AND (
                CASE WHEN json_valid(t.payload_json) THEN json_extract(t.payload_json, '$.settledOverride') END IS NULL
                OR (
                  CASE WHEN json_valid(t.payload_json) THEN json_extract(t.payload_json, '$.settledOverride') END = 'active'
                  AND CASE WHEN json_valid(t.payload_json) THEN json_extract(t.payload_json, '$.snoozedUntil') END IS NOT NULL
                )
              )
              AND CASE WHEN json_valid(t.payload_json) THEN json_extract(t.payload_json, '$.pinnedAt') END IS NULL
              AND json_extract(t.payload_json, '$.autoSettleDisabledAt') IS NULL
              AND (
                CASE WHEN json_valid(t.payload_json) THEN json_extract(t.payload_json, '$.lineage.relationshipToParent') END IS NOT 'subagent'
                OR NOT EXISTS (
                  SELECT 1 FROM orchestration_v2_projection_threads parent
                  WHERE parent.thread_id = CASE WHEN json_valid(t.payload_json) THEN json_extract(t.payload_json, '$.lineage.parentThreadId') END
                    AND parent.deleted_at IS NULL
                    AND parent.archived_at IS NULL
                    AND json_extract(parent.payload_json, '$.settledOverride') IS NOT 'settled'
                )
                -- A pinned or long-lived parent may never settle, so a child also settles once
                -- its own run has ended and its parent holds every result it produced. A
                -- provider-native child has no run of its own; its task record carries its state.
                OR (
                  (
                    r.status IN ('completed', 'interrupted', 'failed', 'cancelled', 'rolled_back')
                    OR (
                      r.run_id IS NULL
                      AND EXISTS (
                        SELECT 1 FROM orchestration_v2_projection_subagents task
                        WHERE task.child_thread_id = t.thread_id
                      )
                    )
                  )
                  AND NOT EXISTS (
                    SELECT 1 FROM orchestration_v2_projection_subagents task
                    WHERE task.child_thread_id = t.thread_id
                      AND (
                        (
                          task.status NOT IN ('completed', 'failed', 'cancelled', 'interrupted')
                          -- A native task that went idle with a completion time has reported back.
                          AND NOT (
                            task.origin = 'provider_native' AND task.status = 'idle'
                            AND task.completed_at IS NOT NULL
                          )
                        )
                        OR task.completion_delivery_state IN ('pending', 'claimed')
                      )
                  )
                )
              )
              AND NOT EXISTS (
                SELECT 1 FROM orchestration_v2_projection_runs active
                WHERE active.thread_id = t.thread_id
                  AND active.status IN ('preparing', 'starting', 'running', 'waiting')
              )
              AND NOT EXISTS (
                SELECT 1 FROM orchestration_v2_projection_runtime_requests request
                WHERE request.thread_id = t.thread_id AND request.status = 'pending'
              )
              AND NOT EXISTS (
                SELECT 1 FROM orchestration_v2_projection_turn_items link
                  INDEXED BY orchestration_v2_projection_turn_items_waiting_link_idx
                WHERE link.thread_id = t.thread_id
                  AND link.type = 'link_request' AND link.status = 'waiting'
                  -- linkCardStillAsks: once the user writes or a later run completes after the
                  -- card, it stops asking.
                  AND NOT EXISTS (
                    SELECT 1 FROM orchestration_v2_projection_runs later
                    WHERE later.thread_id = t.thread_id AND later.status = 'completed'
                      AND later.requested_at > COALESCE(
                        json_extract(link.payload_json, '$.startedAt'), link.updated_at
                      )
                      AND NOT (
        later.status <> 'failed'
        AND EXISTS (
          SELECT 1 FROM orchestration_v2_projection_messages prompt
          WHERE prompt.message_id = json_extract(later.payload_json, '$.userMessageId')
            AND (
        prompt.role = 'user'
        AND lower(trim(json_extract(prompt.payload_json, '$.text'),
        char(9, 10, 11, 12, 13, 32, 160, 5760, 8192, 8193, 8194, 8195,
          8196, 8197, 8198, 8199, 8200, 8201, 8202, 8232, 8233, 8239, 8287, 12288, 65279)
      )) = ?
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
          WHERE compaction.thread_id = later.thread_id AND compaction.run_id = later.run_id
            AND compaction.type = 'compaction'
            AND compaction.status = 'failed'
        )
      )
                  )
                  AND NOT EXISTS (
                    SELECT 1 FROM orchestration_v2_projection_messages message
                    WHERE message.thread_id = t.thread_id AND message.role = 'user'
                      AND json_extract(message.payload_json, '$.createdBy') = 'user'
                      AND json_extract(message.payload_json, '$.scheduledTaskId') IS NULL
                      AND NOT (
        message.role = 'user'
        AND lower(trim(json_extract(message.payload_json, '$.text'),
        char(9, 10, 11, 12, 13, 32, 160, 5760, 8192, 8193, 8194, 8195,
          8196, 8197, 8198, 8199, 8200, 8201, 8202, 8232, 8233, 8239, 8287, 12288, 65279)
      )) = ?
        AND coalesce(json_array_length(message.payload_json, '$.attachments'), 0) = 0
        AND (
          json_extract(message.payload_json, '$.idleCompaction') IS NOT NULL
          OR (
            json_extract(message.payload_json, '$.createdBy') = 'agent'
            AND json_extract(message.payload_json, '$.creationSource') = 'server'
          )
        )
      )
                      AND message.updated_at > COALESCE(
                        json_extract(link.payload_json, '$.startedAt'), link.updated_at
                      )
                  )
              )
            ORDER BY t.updated_at ASC, t.thread_id ASC
