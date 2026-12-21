//! Subagents, plans, checkpoints and what carries context between threads.

use talia_model::{Checkpoint, ContextHandoff, ContextTransfer, Plan, Subagent};
use talia_store::rusqlite::params;
use talia_store::{Query, WriteTx};

use super::{payload, text};
use crate::error::Cause;

pub(super) fn write_subagent(tx: &WriteTx<'_>, subagent: &Subagent) -> Result<(), Cause> {
    let delivery = subagent
        .completion_delivery
        .as_ref()
        .and_then(Option::as_ref)
        .map(|delivery| delivery.state.as_str());
    tx.run(
        "INSERT INTO orchestration_v2_projection_subagents (
           subagent_id, thread_id, run_id, parent_node_id, provider, driver, provider_instance_id,
           provider_thread_id, child_thread_id, origin, status, started_at, completed_at,
           updated_at, completion_delivery_state, payload_json
         )
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?5, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)
         ON CONFLICT(subagent_id)
         DO UPDATE SET
           thread_id = excluded.thread_id,
           run_id = excluded.run_id,
           parent_node_id = excluded.parent_node_id,
           provider = excluded.provider,
           driver = excluded.driver,
           provider_instance_id = excluded.provider_instance_id,
           provider_thread_id = excluded.provider_thread_id,
           child_thread_id = excluded.child_thread_id,
           origin = excluded.origin,
           status = excluded.status,
           started_at = excluded.started_at,
           completed_at = excluded.completed_at,
           updated_at = excluded.updated_at,
           completion_delivery_state = COALESCE(
             excluded.completion_delivery_state,
             orchestration_v2_projection_subagents.completion_delivery_state
           ),
           payload_json = CASE
             WHEN json_type(excluded.payload_json, '$.completionDelivery') IS NULL
               AND json_type(orchestration_v2_projection_subagents.payload_json,
                 '$.completionDelivery') IS NOT NULL
             THEN json_set(excluded.payload_json, '$.completionDelivery',
               json_extract(orchestration_v2_projection_subagents.payload_json,
                 '$.completionDelivery'))
             ELSE excluded.payload_json
           END",
        params![
            text(subagent.id.as_str()),
            text(subagent.thread_id.as_str()),
            subagent.run_id.as_ref().map(|id| text(id.as_str())),
            text(subagent.parent_node_id.as_str()),
            text(subagent.provider_instance_id.as_str()),
            text(subagent.driver.as_str()),
            subagent
                .provider_thread_id
                .as_ref()
                .map(|id| text(id.as_str())),
            subagent
                .child_thread_id
                .as_ref()
                .map(|id| text(id.as_str())),
            subagent.origin.as_str(),
            subagent.status.as_str(),
            subagent.started_at.map(|at| at.to_string()),
            subagent.completed_at.map(|at| at.to_string()),
            subagent.updated_at.to_string(),
            delivery,
            payload(subagent)?,
        ],
    )?;
    Ok(())
}

pub(super) fn write_plan(tx: &WriteTx<'_>, plan: &Plan) -> Result<(), Cause> {
    let (id, thread_id, run_id, node_id, kind, status) = match plan {
        Plan::ProposedPlan(plan) => (
            &plan.id,
            &plan.thread_id,
            &plan.run_id,
            &plan.node_id,
            "proposed_plan",
            plan.status.as_str(),
        ),
        Plan::TodoList(plan) => (
            &plan.id,
            &plan.thread_id,
            &plan.run_id,
            &plan.node_id,
            "todo_list",
            plan.status.as_str(),
        ),
    };
    tx.run(
        "INSERT INTO orchestration_v2_projection_plans (
           plan_id, thread_id, run_id, node_id, kind, status, payload_json
         )
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
         ON CONFLICT(plan_id)
         DO UPDATE SET
           thread_id = excluded.thread_id,
           run_id = excluded.run_id,
           node_id = excluded.node_id,
           kind = excluded.kind,
           status = excluded.status,
           payload_json = excluded.payload_json",
        params![
            text(id.as_str()),
            text(thread_id.as_str()),
            run_id.as_ref().map(|id| text(id.as_str())),
            text(node_id.as_str()),
            kind,
            status,
            payload(plan)?,
        ],
    )?;
    Ok(())
}

pub(super) fn write_checkpoint(tx: &WriteTx<'_>, checkpoint: &Checkpoint) -> Result<(), Cause> {
    tx.run(
        "INSERT INTO orchestration_v2_projection_checkpoints (
           checkpoint_id, thread_id, scope_id, run_id, node_id, ordinal_within_scope,
           app_run_ordinal, status, captured_at, payload_json
         )
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
         ON CONFLICT(checkpoint_id)
         DO UPDATE SET
           thread_id = excluded.thread_id,
           scope_id = excluded.scope_id,
           run_id = excluded.run_id,
           node_id = excluded.node_id,
           ordinal_within_scope = excluded.ordinal_within_scope,
           app_run_ordinal = excluded.app_run_ordinal,
           status = excluded.status,
           captured_at = excluded.captured_at,
           payload_json = excluded.payload_json",
        params![
            text(checkpoint.id.as_str()),
            text(checkpoint.thread_id.as_str()),
            text(checkpoint.scope_id.as_str()),
            checkpoint.run_id.as_ref().map(|id| text(id.as_str())),
            text(checkpoint.node_id.as_str()),
            checkpoint.ordinal_within_scope as i64,
            checkpoint.app_run_ordinal.map(|ordinal| ordinal as i64),
            checkpoint.status.as_str(),
            checkpoint.captured_at.to_string(),
            payload(checkpoint)?,
        ],
    )?;
    Ok(())
}

pub(super) fn write_handoff(tx: &WriteTx<'_>, handoff: &ContextHandoff) -> Result<(), Cause> {
    tx.run(
        "INSERT INTO orchestration_v2_projection_context_handoffs (
           context_handoff_id, thread_id, target_run_id, to_provider_thread_id, strategy, status,
           updated_at, payload_json
         )
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
         ON CONFLICT(context_handoff_id)
         DO UPDATE SET
           thread_id = excluded.thread_id,
           target_run_id = excluded.target_run_id,
           to_provider_thread_id = excluded.to_provider_thread_id,
           strategy = excluded.strategy,
           status = excluded.status,
           updated_at = excluded.updated_at,
           payload_json = excluded.payload_json",
        params![
            text(handoff.id.as_str()),
            text(handoff.thread_id.as_str()),
            text(handoff.target_run_id.as_str()),
            text(handoff.to_provider_thread_id.as_str()),
            handoff.strategy.as_str(),
            handoff.status.as_str(),
            handoff.updated_at.to_string(),
            payload(handoff)?,
        ],
    )?;
    Ok(())
}

pub(super) fn write_transfer(tx: &WriteTx<'_>, transfer: &ContextTransfer) -> Result<(), Cause> {
    tx.run(
        "INSERT INTO orchestration_v2_projection_context_transfers (
           context_transfer_id, source_thread_id, target_thread_id, target_run_id, type, status,
           updated_at, payload_json
         )
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
         ON CONFLICT(context_transfer_id)
         DO UPDATE SET
           source_thread_id = excluded.source_thread_id,
           target_thread_id = excluded.target_thread_id,
           target_run_id = excluded.target_run_id,
           type = excluded.type,
           status = excluded.status,
           updated_at = excluded.updated_at,
           payload_json = excluded.payload_json",
        params![
            text(transfer.id.as_str()),
            text(transfer.source_thread_id.as_str()),
            text(transfer.target_thread_id.as_str()),
            transfer.target_run_id.as_ref().map(|id| text(id.as_str())),
            transfer.r#type.as_str(),
            transfer.status.as_str(),
            transfer.updated_at.to_string(),
            payload(transfer)?,
        ],
    )?;
    Ok(())
}
