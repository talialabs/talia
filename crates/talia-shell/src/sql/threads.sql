-- Upstream's statement, written by upstream/make-fixtures.mjs.
-- ? "/compact"
-- ? "/compact"
-- ? "/compact"
-- ? "/compact"
-- ? "/compact"
-- ? "/compact"
-- ? "/compact"
SELECT
              t.thread_id,
              t.payload_json,
              json_extract(t.payload_json, '$.forkedFrom.type') IS 'run'
      AND CASE WHEN json_valid(t.payload_json) THEN json_extract(t.payload_json, '$.lineage.sideChat') END IS NOT 1 AS inherits_history,
              json_extract(t.payload_json, '$.worktreePath') AS worktree_path,
              presented.run_id AS latest_run_id,
              presented.status AS latest_run_status,
              presented.requested_at AS latest_run_requested_at,
              json_extract(presented.payload_json, '$.startedAt') AS latest_run_started_at,
              presented.completed_at AS latest_run_completed_at,
              EXISTS (
                SELECT 1 FROM orchestration_v2_projection_turn_items stop_request
                  INDEXED BY orchestration_v2_projection_turn_items_stop_request_idx
                WHERE stop_request.thread_id = t.thread_id AND stop_request.run_id = presented.run_id
                  AND stop_request.type = 'run_interrupt_request' AND stop_request.status <> 'cancelled'
              ) AS latest_run_stop_requested,
              EXISTS (
        SELECT 1 FROM orchestration_v2_projection_messages wake
        WHERE wake.message_id = json_extract(presented.payload_json, '$.userMessageId')
          AND json_extract(wake.payload_json, '$.notification.source.kind')
            IN ('background_task', 'background_command', 'command', 'monitor')
          AND json_extract(wake.payload_json, '$.notification.source.work') IS NULL
          AND json_extract(wake.payload_json, '$.notification.outcome') = 'updated'
          AND json_extract(wake.payload_json, '$.delegatedCompletion') IS NULL
      ) AND NOT EXISTS (
        SELECT 1 FROM orchestration_v2_projection_messages steer
        WHERE steer.run_id = presented.run_id
          AND json_extract(steer.payload_json, '$.createdBy') = 'user'
      ) AS latest_run_background_wake,
              CASE
        WHEN NOT (
          presented.status = 'completed'
          AND json_extract(presented.payload_json, '$.output') IS NULL
          AND EXISTS (
            SELECT 1 FROM orchestration_v2_projection_messages prompt
            WHERE prompt.message_id = json_extract(presented.payload_json, '$.userMessageId')
              AND json_extract(prompt.payload_json, '$.scheduledTaskId') IS NOT NULL
          )
        ) THEN NULL
        WHEN EXISTS (
          SELECT 1 FROM orchestration_v2_projection_messages said
          WHERE said.run_id = presented.run_id
            AND said.message_id <> json_extract(presented.payload_json, '$.userMessageId')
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
          WHERE shown.run_id = presented.run_id
            AND shown.inline_work_output = 1
            AND shown.type = 'dynamic_tool'
            AND shown.status = 'completed'
            AND (shown.payload_json LIKE '%sentMessage%' OR shown.payload_json LIKE '%htmlRender%')
        )
      END AS latest_run_quiet_tools_json,
              active.run_id AS active_run_id,
              active.status AS active_run_status,
              -- Mirrors ORCHESTRATION_V2_HANDOFF_BLOCKING_RUN_STATUSES over every run, held ones too.
              EXISTS (
                SELECT 1 FROM orchestration_v2_projection_runs r
                  INDEXED BY orchestration_v2_projection_runs_thread_status_idx
                WHERE r.thread_id = t.thread_id
                  AND r.status IN ('preparing', 'queued', 'starting', 'running', 'waiting')
              ) AS handoff_blocked,
              activity.status AS activity_run_status,
              -- Mirrors orchestrationV2RunWorkStartedAt.
              COALESCE(
                json_extract(activity.payload_json, '$.workStartedAt'),
                json_extract(activity.payload_json, '$.startedAt'),
                activity.requested_at
              ) AS activity_run_started_at,
              CASE
        WHEN json_extract(t.payload_json, '$.creationSource') = 'provider'
          AND CASE WHEN json_valid(t.payload_json) THEN json_extract(t.payload_json, '$.lineage.relationshipToParent') END = 'subagent'
        THEN (
          SELECT n.status
          FROM orchestration_v2_projection_nodes n
            INDEXED BY orchestration_v2_projection_nodes_live_idx
          WHERE n.thread_id = t.thread_id
            AND n.status IN ('pending', 'starting', 'running', 'waiting')
            AND n.kind = 'root_turn' AND n.run_id IS NULL
          ORDER BY n.started_at DESC, n.node_id DESC
          LIMIT 1
        )
      END AS runless_work_status,
              CASE
        WHEN json_extract(t.payload_json, '$.creationSource') = 'provider'
          AND CASE WHEN json_valid(t.payload_json) THEN json_extract(t.payload_json, '$.lineage.relationshipToParent') END = 'subagent'
        THEN (
          SELECT n.started_at
          FROM orchestration_v2_projection_nodes n
            INDEXED BY orchestration_v2_projection_nodes_live_idx
          WHERE n.thread_id = t.thread_id
            AND n.status IN ('pending', 'starting', 'running', 'waiting')
            AND n.kind = 'root_turn' AND n.run_id IS NULL
          ORDER BY n.started_at DESC, n.node_id DESC
          LIMIT 1
        )
      END AS runless_work_started_at,
              (
                SELECT json_extract(session.payload_json, '$.lastError')
                -- Keep bindings outermost: one provider instance can hold every session.
                FROM orchestration_v2_projection_provider_session_bindings binding
                CROSS JOIN orchestration_v2_projection_provider_sessions session
                  ON session.provider_session_id = binding.provider_session_id
                WHERE binding.thread_id = t.thread_id
                  AND session.provider_instance_id = t.provider_instance_id
                ORDER BY session.updated_at DESC, session.provider_session_id DESC
                LIMIT 1
              ) AS last_error,
              (
                SELECT item.payload_json
                FROM orchestration_v2_projection_turn_items item
                WHERE presented.status = 'failed'
                  AND item.thread_id = t.thread_id
                  AND item.run_id = presented.run_id
                  AND item.type = 'error' AND item.status = 'failed'
                  AND item.node_id IS json_extract(presented.payload_json, '$.rootNodeId')
                ORDER BY item.updated_at DESC, item.ordinal DESC, item.turn_item_id DESC
                LIMIT 1
              ) AS terminal_failure_payload_json,
              blocked.run_id AS blocking_run_id,
              blocked.requested_at AS blocking_run_requested_at,
              json_extract(blocked.payload_json, '$.startedAt') AS blocking_run_started_at,
              blocked.completed_at AS blocking_run_completed_at,
              EXISTS (
                SELECT 1 FROM orchestration_v2_projection_turn_items stop_request
                  INDEXED BY orchestration_v2_projection_turn_items_stop_request_idx
                WHERE stop_request.thread_id = t.thread_id AND stop_request.run_id = blocked.run_id
                  AND stop_request.type = 'run_interrupt_request' AND stop_request.status <> 'cancelled'
              ) AS blocking_run_stop_requested,
              EXISTS (
        SELECT 1 FROM orchestration_v2_projection_messages wake
        WHERE wake.message_id = json_extract(blocked.payload_json, '$.userMessageId')
          AND json_extract(wake.payload_json, '$.notification.source.kind')
            IN ('background_task', 'background_command', 'command', 'monitor')
          AND json_extract(wake.payload_json, '$.notification.source.work') IS NULL
          AND json_extract(wake.payload_json, '$.notification.outcome') = 'updated'
          AND json_extract(wake.payload_json, '$.delegatedCompletion') IS NULL
      ) AND NOT EXISTS (
        SELECT 1 FROM orchestration_v2_projection_messages steer
        WHERE steer.run_id = blocked.run_id
          AND json_extract(steer.payload_json, '$.createdBy') = 'user'
      ) AS blocking_run_background_wake,
              (
                SELECT item.payload_json
                FROM orchestration_v2_projection_turn_items item
                WHERE item.thread_id = t.thread_id
                  AND item.run_id = blocked.run_id
                  AND item.type = 'error' AND item.status = 'failed'
                  AND item.node_id IS json_extract(blocked.payload_json, '$.rootNodeId')
                ORDER BY item.updated_at DESC, item.ordinal DESC, item.turn_item_id DESC
                LIMIT 1
              ) AS blocking_failure_payload_json,
              (
                SELECT request.payload_json
                FROM orchestration_v2_projection_runtime_requests request
                WHERE request.thread_id = t.thread_id
                  AND request.status = 'pending'
                ORDER BY (request.kind = 'user_input') ASC,
                  request.created_at DESC, request.runtime_request_id DESC
                LIMIT 1
              ) AS pending_request_payload_json,
              (
                SELECT secret.payload_json
                -- Keep runs outermost and read only live items, so a running run's settled
                -- history is never fetched. The status IN term must match active_run_idx exactly.
                FROM orchestration_v2_projection_runs r
                  INDEXED BY orchestration_v2_projection_runs_thread_status_idx
                CROSS JOIN orchestration_v2_projection_turn_items secret
                  INDEXED BY orchestration_v2_projection_turn_items_active_run_idx
                WHERE r.thread_id = t.thread_id
                  AND r.status IN ('preparing', 'starting', 'running', 'waiting')
                  AND secret.thread_id = t.thread_id AND secret.run_id = r.run_id
                  AND secret.status IN ('pending', 'running', 'waiting')
                  AND secret.type = 'secret_request' AND secret.status = 'waiting'
                ORDER BY secret.updated_at DESC, secret.turn_item_id DESC
                LIMIT 1
              ) AS pending_secret_request_payload_json,
              (
                SELECT link.payload_json
                FROM orchestration_v2_projection_turn_items link
                  INDEXED BY orchestration_v2_projection_turn_items_waiting_link_idx
                WHERE link.thread_id = t.thread_id
                  AND link.type = 'link_request' AND link.status = 'waiting'
                  -- linkCardStillAsks: a later completed run has moved past the card.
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
                ORDER BY link.updated_at DESC, link.turn_item_id DESC
                LIMIT 1
              ) AS pending_link_request_payload_json,
              (
      SELECT message.updated_at
      FROM orchestration_v2_projection_messages message
      WHERE message.thread_id = t.thread_id
        AND message.role = 'user'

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
      WHERE message.thread_id = t.thread_id
        AND message.role = 'user'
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
      ORDER BY message.updated_at DESC, message.message_id DESC
      LIMIT 1
    ) AS latest_user_authored_message_at,
              EXISTS (
                SELECT 1
                FROM orchestration_v2_projection_plans plan
                WHERE plan.thread_id = t.thread_id
                  AND plan.kind = 'proposed_plan'
                  AND plan.status = 'active'
              ) AS has_actionable_proposed_plan
            FROM orchestration_v2_projection_threads t
            LEFT JOIN orchestration_v2_projection_runs active ON active.run_id = (
              SELECT r.run_id
              FROM orchestration_v2_projection_runs r
                INDEXED BY orchestration_v2_projection_runs_thread_status_idx
              WHERE r.thread_id = t.thread_id
                AND r.status IN ('preparing', 'starting', 'running')
                AND NOT (
        r.status <> 'failed'
        AND EXISTS (
          SELECT 1 FROM orchestration_v2_projection_messages prompt
          WHERE prompt.message_id = json_extract(r.payload_json, '$.userMessageId')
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
          WHERE compaction.thread_id = r.thread_id AND compaction.run_id = r.run_id
            AND compaction.type = 'compaction'
            AND compaction.status = 'failed'
        )
      )
              ORDER BY r.ordinal DESC, r.run_id DESC
              LIMIT 1
            )
            LEFT JOIN orchestration_v2_projection_runs activity ON activity.rowid = (
              SELECT r.rowid
              FROM orchestration_v2_projection_runs r
                INDEXED BY orchestration_v2_projection_runs_thread_status_idx
              WHERE r.thread_id = t.thread_id
                AND r.status IN ('preparing', 'starting', 'running', 'waiting')
                AND NOT (
        r.status <> 'failed'
        AND EXISTS (
          SELECT 1 FROM orchestration_v2_projection_messages prompt
          WHERE prompt.message_id = json_extract(r.payload_json, '$.userMessageId')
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
          WHERE compaction.thread_id = r.thread_id AND compaction.run_id = r.run_id
            AND compaction.type = 'compaction'
            AND compaction.status = 'failed'
        )
      )
              ORDER BY r.ordinal DESC, r.run_id DESC
              LIMIT 1
            )
            LEFT JOIN orchestration_v2_projection_runs presented
              ON presented.run_id = (
      SELECT candidate.run_id
      FROM orchestration_v2_projection_runs candidate
      WHERE candidate.thread_id = t.thread_id
        AND NOT (
          candidate.status = 'queued'
          AND json_extract(candidate.payload_json, '$.queueHeld') IS 1
        )
        AND NOT (
          candidate.status = 'cancelled'
          AND json_extract(candidate.payload_json, '$.startedAt') IS NULL
          AND candidate.completed_at IS NOT NULL
          -- A scalar subquery keeps ORDER BY, so the walk starts at the nearest earlier run,
          -- which usually settles it; EXISTS would scan from the oldest.
          AND (
            SELECT 1 FROM orchestration_v2_projection_runs earlier
            WHERE earlier.thread_id = candidate.thread_id
              AND earlier.ordinal < candidate.ordinal
              AND earlier.status <> 'queued'
              AND NOT (
        earlier.status <> 'failed'
        AND EXISTS (
          SELECT 1 FROM orchestration_v2_projection_messages prompt
          WHERE prompt.message_id = json_extract(earlier.payload_json, '$.userMessageId')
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
          WHERE compaction.thread_id = earlier.thread_id AND compaction.run_id = earlier.run_id
            AND compaction.type = 'compaction'
            AND compaction.status = 'failed'
        )
      )
              AND (
                earlier.completed_at IS NULL
                OR julianday(earlier.completed_at) >= julianday(candidate.completed_at)
              )
            ORDER BY earlier.ordinal DESC
            LIMIT 1
          ) IS NOT NULL
        )
        AND NOT (
        candidate.status <> 'failed'
        AND EXISTS (
          SELECT 1 FROM orchestration_v2_projection_messages prompt
          WHERE prompt.message_id = json_extract(candidate.payload_json, '$.userMessageId')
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
          WHERE compaction.thread_id = candidate.thread_id AND compaction.run_id = candidate.run_id
            AND compaction.type = 'compaction'
            AND compaction.status = 'failed'
        )
      )
      ORDER BY candidate.ordinal DESC, candidate.run_id DESC
      LIMIT 1
    )
            LEFT JOIN orchestration_v2_projection_runs blocked ON blocked.run_id = (
              SELECT candidate.run_id
              FROM orchestration_v2_projection_runs candidate
              WHERE candidate.thread_id = t.thread_id
                AND candidate.status <> 'queued'
                AND NOT (
                  candidate.status = 'cancelled'
                  AND json_extract(candidate.payload_json, '$.startedAt') IS NULL
                )
              -- latestExecutedRun: the run that ended last (runRanAfter).
              ORDER BY candidate.completed_at IS NULL DESC, candidate.completed_at DESC,
                candidate.ordinal DESC, candidate.run_id DESC
              LIMIT 1
            ) AND blocked.status = 'failed'
            WHERE t.deleted_at IS NULL
            ORDER BY t.updated_at ASC, t.thread_id ASC
