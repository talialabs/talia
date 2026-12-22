//! Leaving delegated tasks in the outbox while they could not start anyway
//! (`EffectOutbox.ts:438-500`, `setResendWaiting`).

use talia_kernel::DelegateFilter;
use talia_store::{Query, WriteTx};

use crate::error::Failure;

/// The condition for a candidate that `filter` lets through, and what to bind
/// to the parameter `bound` in it.
pub(crate) fn allowed(filter: &DelegateFilter, bound: &str) -> (String, Option<String>) {
    let (held, blocks) = match filter {
        DelegateFilter::None => return (String::new(), None),
        DelegateFilter::All => ("1 = 1".to_owned(), None),
        DelegateFilter::Blocked(blocks) => {
            let blocks: Vec<_> = blocks
                .iter()
                .map(|(instance, model)| (instance.as_str(), model.as_deref()))
                .collect();
            // Names only, which always can be written.
            let blocks = talia_json::to_string(&blocks).unwrap_or_else(|_| "[]".to_owned());
            (blocked_or_starting(bound), Some(blocks))
        }
    };
    let condition = format!(
        "AND NOT EXISTS (SELECT 1 FROM orchestration_v2_projection_runs r \
         JOIN orchestration_v2_projection_threads t ON t.thread_id = r.thread_id \
         JOIN orchestration_v2_projection_messages m \
         ON m.message_id = json_extract(r.payload_json, '$.userMessageId') \
         WHERE candidate.effect_type IN ('provider-turn.start', 'provider-turn.restart') \
         AND r.run_id = json_extract(candidate.payload_json, '$.runId') \
         AND ({held}) \
         AND json_extract(m.payload_json, '$.createdBy') = 'agent' \
         AND (json_extract(t.payload_json, '$.lineage.relationshipToParent') = 'subagent' \
              OR json_extract(t.payload_json, '$.delegatedFrom') IS NOT NULL))"
    );
    (condition, blocks)
}

/// The run's model is at its limit, or has a start that waits or is under way.
fn blocked_or_starting(bound: &str) -> String {
    format!(
        "EXISTS (SELECT 1 FROM json_each({bound}) block \
         WHERE block.value ->> 0 = r.provider_instance_id \
         AND (block.value ->> 1 IS NULL \
              OR block.value ->> 1 = json_extract(r.payload_json, '$.modelSelection.model'))) \
         OR (r.provider_instance_id, json_extract(r.payload_json, '$.modelSelection.model')) IN ( \
         SELECT busy.provider_instance_id, \
         json_extract(busy.payload_json, '$.modelSelection.model') \
         FROM orchestration_v2_effect_outbox running \
         JOIN orchestration_v2_projection_runs busy \
         ON busy.run_id = json_extract(running.payload_json, '$.runId') \
         WHERE running.status = 'running' \
         AND running.effect_type IN ('provider-turn.start', 'provider-turn.restart') \
         AND busy.status = 'starting')"
    )
}

/// False when the worker no longer owns the effect.
pub(crate) fn set_resend_waiting(
    tx: &WriteTx<'_>,
    effect_id: &str,
    worker: &str,
    waiting: bool,
) -> Result<bool, Failure> {
    let changed = tx.run(
        "UPDATE orchestration_v2_effect_outbox SET attempt_count = 1 - ?3 \
         WHERE effect_id = ?1 AND status = 'running' AND lease_owner = ?2 \
         AND attempt_count = ?3",
        (effect_id, worker, i64::from(waiting)),
    )?;
    Ok(changed == 1)
}
