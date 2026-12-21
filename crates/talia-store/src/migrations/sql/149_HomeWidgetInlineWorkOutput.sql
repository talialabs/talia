
    UPDATE orchestration_v2_projection_turn_items
    SET inline_work_output = 1
    WHERE thread_id IN (
        SELECT thread_id FROM orchestration_v2_projection_threads WHERE updated_at >= '2026-12-15'
      )
      AND updated_at >= '2026-12-15' AND type = 'dynamic_tool' AND inline_work_output = 0
      AND payload_json LIKE '%"toolName":"%t3_widget_set"%'
  