-- Upstream's statement, written by tests/upstream/make-limit-fixtures.mjs.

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
            AND t.thread_id = ?5
            AND t.provider_instance_id = r.provider_instance_id
            -- The sweep runs every scheduler tick. Without this list the latest-run
            -- lookup above sorts every run of every thread, tens of milliseconds
            -- for one long thread; only threads with a usage-limit failure qualify.
            AND t.thread_id IN (
              SELECT failure.thread_id FROM orchestration_v2_projection_turn_items failure
              -- Spelled as in 099_BackgroundRecoveryIndexes so the partial index serves it.
              WHERE failure.type = 'error' AND failure.status = 'failed'
                AND failure.thread_id = ?5
                AND CASE WHEN json_valid(failure.payload_json) THEN
                  json_extract(failure.payload_json, '$.failure.class') = 'usage_limit'
                  ELSE 0 END
            )
            AND json_valid(item.payload_json)
            AND json_extract(item.payload_json, '$.failure.class') = 'usage_limit'
            AND (COALESCE(julianday(json_extract(item.payload_json, '$.failure.resetAt')) > julianday(COALESCE(r.completed_at, r.requested_at)), 0) OR ((
      json_extract(r.payload_json, '$.usageLimitContinuationOfRunId') IS NOT NULL AND NOT COALESCE(julianday(json_extract(item.payload_json, '$.failure.resetAt')) > julianday(COALESCE(r.completed_at, r.requested_at)), 0)
    ) AND c3.run_id IS NULL))
            AND t.archived_at IS NULL
            AND json_extract(t.payload_json, '$.settledOverride') IS NOT 'settled'
            AND (
              (
                json_extract(t.payload_json, '$.limitRecovery.runId') IS r.run_id
                AND (
                  json_extract(t.payload_json, '$.limitRecovery.resetAt') IS json_extract(item.payload_json, '$.failure.resetAt')
                  OR NOT COALESCE(julianday(json_extract(item.payload_json, '$.failure.resetAt')) > julianday(COALESCE(r.completed_at, r.requested_at)), 0)
                )
                AND json_extract(t.payload_json, '$.limitRecovery.autoResume') = 1
                AND (
                  ?4
                  OR (
                    julianday(json_extract(t.payload_json, '$.limitRecovery.resetAt')) <= julianday(?1)
                    AND (
                      json_extract(t.payload_json, '$.snoozedUntil') IS NULL
                      OR julianday(json_extract(t.payload_json, '$.snoozedUntil')) <= julianday(?1)
                    )
                  )
                )
              )
              OR (
                (
                  json_extract(t.payload_json, '$.limitRecovery.runId') IS NOT r.run_id
                  OR (
                    json_extract(t.payload_json, '$.limitRecovery.resetAt') IS NOT json_extract(item.payload_json, '$.failure.resetAt')
                    AND COALESCE(julianday(json_extract(item.payload_json, '$.failure.resetAt')) > julianday(COALESCE(r.completed_at, r.requested_at)), 0)
                  )
                )
                AND (
                  ?2
                  OR (?3 AND julianday(json_extract(item.payload_json, '$.failure.resetAt')) > julianday(?1))
                  -- A per-thread resume of the run a refused continuation retries carries over.
                  OR (
                    (
      json_extract(r.payload_json, '$.usageLimitContinuationOfRunId') IS NOT NULL AND NOT COALESCE(julianday(json_extract(item.payload_json, '$.failure.resetAt')) > julianday(COALESCE(r.completed_at, r.requested_at)), 0)
    )
                    AND json_extract(t.payload_json, '$.limitRecovery.runId') IS json_extract(r.payload_json, '$.usageLimitContinuationOfRunId')
                    AND json_extract(t.payload_json, '$.limitRecovery.autoResume') = 1
                  )
                )
                -- A subagent of a settled, archived or deleted parent is abandoned work.
                AND NOT EXISTS (
                  SELECT 1 FROM orchestration_v2_projection_threads parent
                  WHERE json_extract(t.payload_json, '$.lineage.relationshipToParent') = 'subagent'
                    AND parent.thread_id = json_extract(t.payload_json, '$.lineage.parentThreadId')
                    AND (
                      json_extract(parent.payload_json, '$.settledOverride') = 'settled'
                      OR json_extract(parent.payload_json, '$.archivedAt') IS NOT NULL
                      OR parent.deleted_at IS NOT NULL
                    )
                )
              )
            )
            AND NOT EXISTS (
              SELECT 1 FROM orchestration_v2_projection_runtime_requests request
              WHERE request.thread_id = t.thread_id AND request.status = 'pending'
            )
          ORDER BY t.thread_id

