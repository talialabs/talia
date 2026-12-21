
    CREATE INDEX IF NOT EXISTS workflow_steps_thread
    ON workflow_steps (run_id, started_at)
    WHERE thread_id IS NOT NULL
  