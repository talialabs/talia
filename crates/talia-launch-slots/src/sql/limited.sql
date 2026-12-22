-- Upstream's statement, written by tests/upstream/limited.mjs.

          SELECT t.payload_json, r.run_id, r.completed_at, r.requested_at,
            json_extract(r.payload_json, '$.modelSelection.model') AS run_model,
            item.payload_json AS failure_payload_json,
            json_extract(r.payload_json, '$.usageLimitContinuationOfRunId') AS continuation_of_run_id,
            CASE WHEN (
      json_extract(r.payload_json, '$.usageLimitContinuationOfRunId') IS NOT NULL AND NOT COALESCE(julianday(json_extract(item.payload_json, '$.failure.resetAt')) > julianday(COALESCE(r.completed_at, r.requested_at)), 0)
    )
              THEN 1 + (c1.run_id IS NOT NULL) + (c2.run_id IS NOT NULL)
              ELSE 0
            END AS refusals,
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
            ) AS last_error
          FROM orchestration_v2_projection_threads t
          INNER JOIN orchestration_v2_projection_runs r ON r.run_id = (
            SELECT latest.run_id FROM orchestration_v2_projection_runs latest
            WHERE latest.thread_id = t.thread_id
              AND latest.status <> 'queued'
              AND NOT (
                latest.status = 'cancelled'
                AND json_extract(latest.payload_json, '$.startedAt') IS NULL
              )
            -- latestExecutedRun: the run that ended last (runRanAfter).
            ORDER BY latest.completed_at IS NULL DESC, latest.completed_at DESC,
              latest.ordinal DESC, latest.run_id DESC
            LIMIT 1
          ) AND r.status = 'failed'
          INNER JOIN orchestration_v2_projection_turn_items item ON item.turn_item_id = (
            SELECT error.turn_item_id FROM orchestration_v2_projection_turn_items error
            WHERE error.thread_id = t.thread_id AND error.run_id = r.run_id
              AND error.type = 'error' AND error.status = 'failed'
              AND error.node_id IS json_extract(r.payload_json, '$.rootNodeId')
            ORDER BY error.updated_at DESC, error.ordinal DESC, error.turn_item_id DESC
            LIMIT 1
          )
          LEFT JOIN orchestration_v2_projection_runs c1
        ON c1.run_id = json_extract(r.payload_json, '$.usageLimitContinuationOfRunId')
        AND c1.thread_id = t.thread_id
        AND c1.status = 'failed'
        AND json_extract(c1.payload_json, '$.usageLimitContinuationOfRunId') IS NOT NULL
        AND COALESCE((
          SELECT json_extract(error.payload_json, '$.failure.class') = 'usage_limit'
            AND NOT COALESCE(julianday(json_extract(error.payload_json, '$.failure.resetAt'))
              > julianday(COALESCE(c1.completed_at, c1.requested_at)), 0)
          FROM orchestration_v2_projection_turn_items error
          WHERE error.thread_id = t.thread_id AND error.run_id = c1.run_id
            AND error.type = 'error' AND error.status = 'failed'
            AND error.node_id IS json_extract(c1.payload_json, '$.rootNodeId')
          ORDER BY error.updated_at DESC, error.ordinal DESC, error.turn_item_id DESC
          LIMIT 1
        ), 0)
          LEFT JOIN orchestration_v2_projection_runs c2
        ON c2.run_id = json_extract(c1.payload_json, '$.usageLimitContinuationOfRunId')
        AND c2.thread_id = t.thread_id
        AND c2.status = 'failed'
        AND json_extract(c2.payload_json, '$.usageLimitContinuationOfRunId') IS NOT NULL
        AND COALESCE((
          SELECT json_extract(error.payload_json, '$.failure.class') = 'usage_limit'
            AND NOT COALESCE(julianday(json_extract(error.payload_json, '$.failure.resetAt'))
              > julianday(COALESCE(c2.completed_at, c2.requested_at)), 0)
          FROM orchestration_v2_projection_turn_items error
          WHERE error.thread_id = t.thread_id AND error.run_id = c2.run_id
            AND error.type = 'error' AND error.status = 'failed'
            AND error.node_id IS json_extract(c2.payload_json, '$.rootNodeId')
          ORDER BY error.updated_at DESC, error.ordinal DESC, error.turn_item_id DESC
          LIMIT 1
        ), 0)
          LEFT JOIN orchestration_v2_projection_runs c3
        ON c3.run_id = json_extract(c2.payload_json, '$.usageLimitContinuationOfRunId')
        AND c3.thread_id = t.thread_id
        AND c3.status = 'failed'
        AND json_extract(c3.payload_json, '$.usageLimitContinuationOfRunId') IS NOT NULL
        AND COALESCE((
          SELECT json_extract(error.payload_json, '$.failure.class') = 'usage_limit'
            AND NOT COALESCE(julianday(json_extract(error.payload_json, '$.failure.resetAt'))
              > julianday(COALESCE(c3.completed_at, c3.requested_at)), 0)
          FROM orchestration_v2_projection_turn_items error
          WHERE error.thread_id = t.thread_id AND error.run_id = c3.run_id
            AND error.type = 'error' AND error.status = 'failed'
            AND error.node_id IS json_extract(c3.payload_json, '$.rootNodeId')
          ORDER BY error.updated_at DESC, error.ordinal DESC, error.turn_item_id DESC
          LIMIT 1
        ), 0)
          WHERE t.deleted_at IS NULL
            AND 1
            AND t.provider_instance_id = r.provider_instance_id
            -- The sweep runs every scheduler tick. Without this list the latest-run
            -- lookup above sorts every run of every thread, tens of milliseconds
            -- for one long thread; only threads with a usage-limit failure qualify.
            AND t.thread_id IN (
              SELECT failure.thread_id FROM orchestration_v2_projection_turn_items failure
              -- Spelled as in 099_BackgroundRecoveryIndexes so the partial index serves it.
              WHERE failure.type = 'error' AND failure.status = 'failed'
                AND 1
                AND CASE WHEN json_valid(failure.payload_json) THEN
                  json_extract(failure.payload_json, '$.failure.class') = 'usage_limit'
                  ELSE 0 END
            )
            AND json_valid(item.payload_json)
            AND json_extract(item.payload_json, '$.failure.class') = 'usage_limit'
            AND (julianday(json_extract(item.payload_json, '$.failure.resetAt')) > julianday(?1)
                  OR (json_extract(item.payload_json, '$.failure.resetAt') IS NULL
                      AND julianday(r.completed_at) > julianday(?1, '-7 days')))
          ORDER BY t.thread_id

