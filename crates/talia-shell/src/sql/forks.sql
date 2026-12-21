-- Upstream's statement, written by upstream/make-fixtures.mjs.
-- ? "[\"t-fork\",\"t-fork-fork\"]"
WITH RECURSIVE ancestry(thread_id) AS (
          SELECT value FROM json_each(?)
          UNION
          SELECT json_extract(t.payload_json, '$.forkedFrom.threadId')
          FROM ancestry
          CROSS JOIN orchestration_v2_projection_threads t ON t.thread_id = ancestry.thread_id
          WHERE json_extract(t.payload_json, '$.forkedFrom.type') IS 'run'
      AND CASE WHEN json_valid(t.payload_json) THEN json_extract(t.payload_json, '$.lineage.sideChat') END IS NOT 1
        )
        SELECT t.thread_id, t.fork_run_ids_json,
          json_extract(t.payload_json, '$.createdAt') AS created_at,
          source.thread_id AS source_thread_id, cut.ordinal AS source_ordinal,
          CASE WHEN json_extract(source.payload_json, '$.historyOrigin') = 'v1_import'
            THEN COALESCE((
              SELECT item_count FROM orchestration_v2_projection_turn_item_counts
              WHERE thread_id = source.thread_id AND run_key = ''
            ), 0) ELSE 0 END AS runless_item_count
        FROM ancestry
        CROSS JOIN orchestration_v2_projection_threads t ON t.thread_id = ancestry.thread_id
        CROSS JOIN orchestration_v2_projection_threads source
          ON source.thread_id = json_extract(t.payload_json, '$.forkedFrom.threadId')
        LEFT JOIN orchestration_v2_projection_runs cut
          ON cut.thread_id = source.thread_id
          AND cut.run_id = json_extract(t.payload_json, '$.forkedFrom.runId')
        WHERE json_extract(t.payload_json, '$.forkedFrom.type') IS 'run'
      AND CASE WHEN json_valid(t.payload_json) THEN json_extract(t.payload_json, '$.lineage.sideChat') END IS NOT 1
