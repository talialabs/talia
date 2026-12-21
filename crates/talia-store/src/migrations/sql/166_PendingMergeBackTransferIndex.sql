
    CREATE INDEX IF NOT EXISTS orchestration_v2_projection_context_transfers_pending_merge_back_idx
    ON orchestration_v2_projection_context_transfers(source_thread_id, target_thread_id)
    WHERE type = 'merge_back' AND status = 'pending'
  