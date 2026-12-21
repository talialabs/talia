
    CREATE INDEX IF NOT EXISTS workflow_run_references_key ON workflow_run_references (key)
  
--;;

    CREATE INDEX IF NOT EXISTS workflow_run_references_url ON workflow_run_references (url)
    WHERE url IS NOT NULL
  