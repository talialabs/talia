
    CREATE INDEX IF NOT EXISTS workflow_mail_expires_at
    ON workflow_mail (expires_at)
  
--;;

    CREATE INDEX IF NOT EXISTS workflow_signals_kept_until
    ON workflow_signals (kept_until)
  