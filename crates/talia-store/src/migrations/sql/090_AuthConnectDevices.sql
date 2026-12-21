
      ALTER TABLE auth_pairing_links
      ADD COLUMN requires_connect_approval INTEGER NOT NULL DEFAULT 0
    
--;;

      ALTER TABLE auth_pairing_links
      ADD COLUMN requested_client_json TEXT
    
--;;

      ALTER TABLE auth_sessions
      ADD COLUMN proof_key_thumbprint TEXT
    
--;;

    CREATE TABLE IF NOT EXISTS auth_connect_devices (
      proof_key_thumbprint TEXT PRIMARY KEY,
      client_json TEXT,
      approved_at TEXT NOT NULL
    )
  