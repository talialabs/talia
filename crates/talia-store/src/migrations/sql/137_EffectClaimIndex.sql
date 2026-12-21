DROP INDEX IF EXISTS orchestration_v2_effect_outbox_claim_idx
--;;

    CREATE INDEX orchestration_v2_effect_outbox_claim_idx
    ON orchestration_v2_effect_outbox(status, available_at, created_at, effect_id)
  