//! `thread.stop` (`Orchestrator.ts:16957-17091`): Stop as the web app sends it,
//! naming no run. It interrupts what runs and holds the queue; with no turn to
//! interrupt it ends what could still start one.

use std::collections::HashSet;

use talia_contracts::{
    OrchestrationV2CommandRunInterrupt as RunInterrupt,
    OrchestrationV2CommandThreadStop as ThreadStop, OrchestrationV2SubagentOrigin as Origin,
};
use talia_kernel::{Decide, DispatchError, EffectRequest, Plan, RecordFilter};
use talia_model::*;
use talia_rules::{TurnItemFields, WorkStatus, is_live_run, latest_executed_run};

use crate::Services;
use crate::background::{Dying, end_native_subagent_trees, has_pending_work};
use crate::hold::{hold_stopped_thread, mark_stopped_run};
use crate::interrupt::run_interrupt;
use crate::orphans::cancel_idle_orphans;
use crate::support::*;

pub(crate) async fn stop(
    services: &Services,
    cx: &mut Decide<'_>,
    command: &Command,
    sent: &ThreadStop,
) -> Result<(), DispatchError> {
    let thread_id = command.thread_id().clone();
    let filter = RecordFilter {
        turn_item_types: Some(vec!["command_execution", "dynamic_tool", "subagent"]),
        turn_item_statuses: Some(vec!["pending", "running", "waiting"]),
        ..RecordFilter::default()
    };
    let items = cx.records(&thread_id, &[RecordField::TurnItems], filter);
    let items = items.await?.turn_items;
    let filter = RecordFilter {
        stop_run_ids: Some(
            items
                .iter()
                .filter_map(|item| item.run_id().cloned())
                .collect(),
        ),
        ..RecordFilter::default()
    };
    let fields = [
        RecordField::Runs,
        RecordField::ProviderThreads,
        RecordField::Subagents,
    ];
    let mut records = cx.records(&thread_id, &fields, filter).await?;
    records.turn_items = items;
    if records.thread.deleted_at.is_some() {
        return Ok(());
    }
    let reason = value(&sent.reason);
    let delegated = value(&sent.stop_delegated_tasks) != Some(&false)
        && records.subagents.iter().any(|task| {
            task.origin == Origin::AppOwned
                && (task.child_thread_id.is_some() || task.remote_child.is_some())
        });

    let latest = records.runs.iter().rev();
    let latest = { latest }.find(|run| run.status != RunStatus::Queued);
    let running = records.runs.iter().rev().find(|run| {
        matches!(
            run.status,
            RunStatus::Preparing | RunStatus::Starting | RunStatus::Running
        )
    });
    let target = running.or_else(|| latest.filter(|run| has_pending_work(run, &records)));
    let mut interrupted = false;
    if let Some(target) = target {
        let interrupt = RunInterrupt {
            r#type: Default::default(),
            command_id: command.command_id().clone(),
            thread_id: thread_id.clone(),
            run_id: target.id.clone(),
            reason: sent.reason.clone(),
            hold_queue: Some(Some(true)),
        };
        let as_interrupt = Command::from(ClientCommand::RunInterrupt(interrupt.clone()));
        match run_interrupt(services, cx, &as_interrupt, &interrupt, false).await {
            Ok(()) => interrupted = true,
            // A failed interrupt may have written part of its events. Stop
            // must still commit, so what it wrote is dropped.
            Err(error) => {
                let run = &target.id;
                tracing::warn!(%thread_id, %run, %error, "thread.stop could not interrupt the run");
                cx.plan = Plan::default();
            }
        }
    }
    if !interrupted {
        leave_stopped(services, cx, command, &records, target, reason).await?;
    }
    cancel_idle_orphans(cx, command, &records.subagents, &records.turn_items).await?;
    // Queued after the interrupt, since a thread's effects run in order.
    if delegated {
        cx.effect(
            command,
            "delegated-tasks.stop",
            EffectRequest::DelegatedTasksStop {
                reason: reason.cloned(),
            },
        );
    }
    Ok(())
}

/// Records that Stop reached the turn it could not interrupt and the thread's
/// last executed run, so a late tool call from their agent starts nothing.
async fn leave_stopped(
    services: &Services,
    cx: &mut Decide<'_>,
    command: &Command,
    records: &ThreadRecords,
    target: Option<&Run>,
    reason: Option<&String>,
) -> Result<(), DispatchError> {
    let reason = reason.map(String::as_str);
    let now = cx.now();
    let executed = latest_executed_run(&records.runs)
        .filter(|run| !is_live_run(run) && target.is_none_or(|target| target.id != run.id));
    for run in target.into_iter().chain(executed) {
        // The record still stops a late tool call, but a run that ended with
        // nothing left to continue loses no work to Stop.
        let mut ended = target.is_none_or(|target| target.id != run.id);
        if ended {
            let effect = format!("effect:restart-continuation:{}", run.id);
            let continues = cx.reads.effect_is_unsettled(&effect).await;
            ended = !continues.map_err(|error| projection(command.thread_id(), error))?;
        }
        mark_stopped_run(cx, command, run, reason, ended, now).await?;
    }
    // Record and item are written together, so an active record without a live
    // item lost its end.
    let stale: Vec<&Subagent> = (records.subagents.iter())
        .filter(|task| {
            target.is_none()
                && task.origin == Origin::ProviderNative
                && task.run_id.is_some()
                && task.status.is_work_active()
                && !records.turn_items.iter().any(
                    |item| matches!(item, TurnItem::Subagent(item) if item.subagent_id == task.id),
                )
        })
        .collect();
    if !stale.is_empty() {
        let filter = RecordFilter {
            node_ids: Some(stale.iter().map(|task| task.id.clone()).collect()),
            ..RecordFilter::default()
        };
        let nodes = cx.records(command.thread_id(), &[RecordField::Nodes], filter);
        let mut with_nodes = records.clone();
        with_nodes.nodes = nodes.await?.nodes;
        let dying = stale.into_iter().map(Dying::native);
        end_native_subagent_trees(cx, &with_nodes, dying, &mut HashSet::new(), now).await?;
    }
    hold_stopped_thread(services, cx, command, records, reason, now).await
}
