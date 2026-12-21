
    CREATE INDEX IF NOT EXISTS orchestration_v2_projection_threads_guest_share_idx
    ON orchestration_v2_projection_threads(
      CASE WHEN json_valid(payload_json) THEN json_extract(payload_json, '$.guestShare.id') END
    )
    WHERE CASE WHEN json_valid(payload_json) THEN json_extract(payload_json, '$.guestShare.id') END IS NOT NULL
  