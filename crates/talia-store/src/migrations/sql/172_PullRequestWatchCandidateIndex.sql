
    CREATE INDEX IF NOT EXISTS orchestration_v2_projection_threads_pull_request_watch_idx
    ON orchestration_v2_projection_threads(thread_id)
    WHERE deleted_at IS NULL AND archived_at IS NULL
  AND (instr(payload_json, '"watch"') > 0 OR instr(payload_json, char(92) || 'u00') > 0)
  