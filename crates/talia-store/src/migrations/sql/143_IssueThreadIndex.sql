
    CREATE INDEX IF NOT EXISTS orchestration_v2_projection_threads_issues_idx
    ON orchestration_v2_projection_threads(updated_at DESC, thread_id ASC)
    WHERE deleted_at IS NULL
      AND (CASE WHEN json_valid(payload_json) THEN json_type(payload_json, '$.issues[0]') END) IS NOT NULL
  