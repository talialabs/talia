
    CREATE INDEX IF NOT EXISTS orchestration_v2_projection_runs_fresh_context_idx
    ON orchestration_v2_projection_runs(thread_id, ordinal)
    WHERE json_valid(payload_json)
      AND json_extract(payload_json, '$.freshContext') = 1
  