-- Upstream's statement, written by tests/upstream/make-limit-fixtures.mjs.

          SELECT
            MIN(CASE WHEN julianday(reset_at) > julianday(?1)
              THEN (julianday(reset_at) - 2440587.5) * 86400000 END) AS reset_ms,
            MIN(CASE WHEN julianday(snoozed_until) > julianday(?1)
              THEN (julianday(snoozed_until) - 2440587.5) * 86400000 END) AS snooze_ms
          FROM (
            SELECT
              CASE WHEN json_valid(payload_json) THEN json_extract(payload_json, '$.limitRecovery.resetAt') END AS reset_at,
              CASE WHEN json_valid(payload_json) THEN json_extract(payload_json, '$.snoozedUntil') END AS snoozed_until
            FROM orchestration_v2_projection_threads
            WHERE deleted_at IS NULL
              AND CASE WHEN json_valid(payload_json) THEN json_extract(payload_json, '$.limitRecovery.autoResume') END = 1
          )

