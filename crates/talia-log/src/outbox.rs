//! `orchestration_v2_effect_outbox` (`orchestration-v2/EffectOutbox.ts`).

use talia_contracts::stored;
use talia_kernel::{CancelEffects, PendingEffect};
use talia_model::{ThreadId, Timestamp};
use talia_store::{Query, WriteTx};

use crate::error::Failure;

/// Stores effect rows. One that is already there is left as it is.
pub(crate) fn enqueue(
    tx: &WriteTx<'_>,
    effects: &[PendingEffect],
    now: Timestamp,
) -> Result<(), Failure> {
    let now = now.to_string();
    for effect in effects {
        let payload = stored::with(|| talia_json::to_string(&effect.request))?;
        let available_at = effect
            .available_at
            .map_or_else(|| now.clone(), |at| at.to_string());
        tx.run(
            "INSERT INTO orchestration_v2_effect_outbox (effect_id, command_id, thread_id, \
             effect_type, payload_json, status, attempt_count, available_at, created_at, \
             updated_at) VALUES (?1, ?2, ?3, ?4, ?5, 'pending', 0, ?6, ?7, ?7) \
             ON CONFLICT(effect_id) DO NOTHING",
            (
                &effect.id,
                effect.command_id.as_str(),
                effect.thread_id.as_str(),
                effect.request.kind(),
                payload,
                available_at,
                &now,
            ),
        )?;
    }
    Ok(())
}

/// Cancels the unfinished effects of `own` and the further threads, and
/// returns their ids.
pub(crate) fn cancel(
    tx: &WriteTx<'_>,
    own: &ThreadId,
    cancel: &CancelEffects,
    now: Timestamp,
) -> Result<Vec<String>, Failure> {
    if cancel.kinds.is_empty() {
        return Ok(Vec::new());
    }
    let mut threads = vec![own.as_str()];
    threads.extend(cancel.thread_ids.iter().map(|id| id.as_str()));
    let threads = talia_json::to_string(&threads)?;
    let kinds = talia_json::to_string(&cancel.kinds)?;
    let mut statement = tx.prepare_cached(
        "UPDATE orchestration_v2_effect_outbox SET status = 'cancelled', lease_owner = NULL, \
         completed_at = ?1, updated_at = ?1, last_error = ?2 \
         WHERE thread_id IN (SELECT value FROM json_each(?3)) \
         AND status IN ('pending', 'running') \
         AND effect_type IN (SELECT value FROM json_each(?4)) RETURNING effect_id",
    )?;
    let rows = statement.query_map((now.to_string(), &cancel.reason, threads, kinds), |row| {
        row.get(0)
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}
