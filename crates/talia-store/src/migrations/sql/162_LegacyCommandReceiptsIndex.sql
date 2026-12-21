
    CREATE INDEX IF NOT EXISTS orchestration_command_receipts_legacy_thread_idx
    ON orchestration_command_receipts(command_type)
    WHERE command_type = 'legacy'
      AND aggregate_kind = 'thread'
  