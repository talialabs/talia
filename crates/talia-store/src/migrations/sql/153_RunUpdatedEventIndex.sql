
    CREATE INDEX IF NOT EXISTS orchestration_events_v2_run_updated_idx
    ON orchestration_events(stream_id, sequence)
    WHERE application_event_version = 2
      AND aggregate_kind = 'thread'
      AND event_type = 'run.updated'
  