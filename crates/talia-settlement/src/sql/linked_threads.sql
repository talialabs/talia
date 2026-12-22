-- Upstream's statement, written by tests/upstream/make-fixtures.mjs.
SELECT thread_id, payload_json
          FROM orchestration_v2_projection_threads
          WHERE deleted_at IS NULL

            AND (CASE WHEN json_valid(payload_json) THEN json_type(payload_json, '$.pullRequests[0]') END) IS NOT NULL
          ORDER BY updated_at ASC, thread_id ASC
