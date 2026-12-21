-- Upstream's statement, written by upstream/make-fixtures.mjs.
-- ? "{\"t-source\":1,\"t-fork\":1}"
SELECT r.thread_id, r.run_id, r.ordinal,
          CASE WHEN r.status = 'rolled_back' THEN r.completed_at END AS rolled_back_at,
          counts.item_count - CASE
            -- A cancelled run can still hold queued input after rollback.
            WHEN r.status IN ('queued', 'cancelled') OR (
              r.status = 'rolled_back' AND EXISTS (
                SELECT 1 FROM orchestration_v2_projection_run_attempts attempt
                WHERE attempt.run_id = r.run_id AND attempt.status = 'cancelled'
              )
            ) THEN (
      SELECT COUNT(*)
      FROM orchestration_v2_projection_turn_items held
        INDEXED BY orchestration_v2_projection_turn_items_queued_input_idx
      WHERE held.run_id = counts.run_key
        AND held.type = 'user_message'
        AND json_valid(held.payload_json)
        AND json_extract(held.payload_json, '$.inputIntent') = 'queued_turn'
        AND NOT EXISTS (
          SELECT 1 FROM orchestration_v2_projection_runs AS started
          WHERE started.run_id = held.run_id
            AND started.status <> 'queued'
            AND json_extract(started.payload_json, '$.startedAt') IS NOT NULL
        )
    ) ELSE 0 END AS item_count
        FROM json_each(?) AS limits
        CROSS JOIN orchestration_v2_projection_runs r
          INDEXED BY orchestration_v2_projection_runs_thread_ordinal_idx
          ON r.thread_id = limits.key AND r.ordinal <= limits.value
        CROSS JOIN orchestration_v2_projection_turn_item_counts counts
          ON counts.thread_id = r.thread_id AND counts.run_key = r.run_id AND counts.run_key <> ''
