-- Upstream's statement, written by upstream/make-fixtures.mjs.
-- ? "[\"t-new\",\"t-running\",\"t-stopping\"
SELECT thread_id, payload_json
            FROM orchestration_v2_projection_provider_threads
            WHERE thread_id IN (SELECT value FROM json_each(?))
