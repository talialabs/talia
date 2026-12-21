DROP INDEX IF EXISTS workflow_runs_parent
--;;

    CREATE INDEX IF NOT EXISTS workflow_runs_parent_wait
    ON workflow_runs (parent_run_id, parent_wait)
  