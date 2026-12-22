-- Upstream's statement, written by tests/upstream/make-fixtures.mjs.
-- ? "[\"c-native-idle\",\"c-of-settled-unfin
SELECT thread_id, payload_json
            FROM orchestration_v2_projection_provider_threads
            WHERE thread_id IN (SELECT value FROM json_each(?))
