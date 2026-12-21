
    CREATE INDEX IF NOT EXISTS orchestration_v2_projection_subagents_remote_idx
    ON orchestration_v2_projection_subagents((
  json_type(payload_json, '$.result') = 'null'
  OR (
    json_extract(payload_json, '$.status') IN ('cancelled', 'interrupted')
    AND json_type(payload_json, '$.remoteChild.stoppedThere') IS NOT 'true'
  )
  OR json_type(payload_json, '$.remoteChild.stoppedThere') = 'false'
), thread_id)
    WHERE origin = 'app_owned' AND child_thread_id IS NULL
  AND json_valid(payload_json) AND json_type(payload_json, '$.remoteChild') = 'object'
  