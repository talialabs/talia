//! What the server does once it has asked an agent to stop:
//! `thread.background-work.settle` and `thread.interrupt.unresponsive`
//! (`Orchestrator.ts:15949-16145`).

use talia_contracts::OrchestrationV2SubagentOrigin as Origin;
use talia_kernel::{CancelEffects, Decide, DispatchError, ReadError, RecordFilter};
use talia_model::*;
use talia_rules::{TurnItemFields, WorkStatus, is_live_run};

use crate::Services;
use crate::background::{
    Ending, end_orphaned_native_subagent, end_runless_root_turns, settle_background_work,
};
use crate::settle::settle_interrupted_run;
use crate::support::*;

const ACTIVE: [&str; 3] = ["pending", "running", "waiting"];

/// The provider did not confirm it stopped. The request is marked so the user
/// is offered Force stop.
pub(crate) async fn unresponsive(
    cx: &mut Decide<'_>,
    command: &Command,
    provider_turn_id: &ProviderTurnId,
) -> Result<(), DispatchError> {
    let thread_id = command.thread_id().clone();
    let filter = RecordFilter {
        provider_turn_ids: Some(vec![provider_turn_id.clone()]),
        ..RecordFilter::default()
    };
    let turns = cx.records(&thread_id, &[RecordField::ProviderTurns], filter);
    let turn = turns.await?.provider_turns.into_iter().next();
    let runs = cx.records(&thread_id, &[RecordField::Runs], RecordFilter::default());
    let runs = runs.await?.runs;
    // A settled run still counts: Stop may have targeted its background work.
    let run = turn.and_then(|turn| {
        let runs = runs.iter();
        { runs }.find(|run| run.active_attempt_id == turn.run_attempt_id)
    });
    let Some(run) = run else { return Ok(()) };
    let filter = RecordFilter {
        turn_item_types: Some(vec!["run_interrupt_request", "run_interrupt_result"]),
        turn_item_statuses: Some(vec!["completed", "interrupted"]),
        turn_item_run_ids: Some(vec![Some(run.id.clone())]),
        ..RecordFilter::default()
    };
    let items = cx.records(&thread_id, &[RecordField::TurnItems], filter);
    let items = items.await?.turn_items;
    // A provider that stopped late already wrote the result; it needs no Force stop.
    let stopped = items
        .iter()
        .any(|item| matches!(item, TurnItem::RunInterruptResult(_)));
    let request = items.iter().find_map(|item| match item {
        TurnItem::RunInterruptRequest(request) => Some(request),
        _ => None,
    });
    let Some(request) = request.filter(|r| !stopped && r.unresponsive_at.is_none()) else {
        return Ok(());
    };
    let now = cx.now();
    let mut request = request.clone();
    request.unresponsive_at = Some(now);
    request.updated_at = now;
    let scope = Scope::new(thread_id, now)
        .run(Some(&run.id))
        .node(request.node_id.as_ref())
        .instance(Some(&run.provider_instance_id));
    scope.item(cx, TurnItem::RunInterruptRequest(request));
    Ok(())
}

/// Ends what Stop left running: the run its agent's events have not ended, and
/// the work in the background.
pub(crate) async fn settle(
    services: &Services,
    cx: &mut Decide<'_>,
    command: &Command,
    provider_thread_id: &ProviderThreadId,
    provider_turn_id: &ProviderTurnId,
    reason: Option<&str>,
    subagent: Option<&SubagentStopped>,
) -> Result<(), DispatchError> {
    let thread_id = command.thread_id().clone();
    let fields = [
        RecordField::Subagents,
        RecordField::TurnItems,
        RecordField::ProviderThreads,
    ];
    let filter = RecordFilter {
        turn_item_types: Some(vec![
            "command_execution",
            "dynamic_tool",
            "subagent",
            "assistant_message",
            "reasoning",
        ]),
        turn_item_statuses: Some(ACTIVE.to_vec()),
        ..RecordFilter::default()
    };
    let mut records = cx.records(&thread_id, &fields, filter).await?;
    if let Some(subagent) = subagent {
        return end_subagent(cx, command, records, subagent).await;
    }
    let filter = RecordFilter {
        provider_turn_ids: Some(vec![provider_turn_id.clone()]),
        ..RecordFilter::default()
    };
    let turns = cx.records(&thread_id, &[RecordField::ProviderTurns], filter);
    let Some(turn) = turns.await?.provider_turns.into_iter().next() else {
        return Ok(());
    };
    let Some(attempt_id) = turn.run_attempt_id.clone() else {
        return Ok(());
    };
    let filter = RecordFilter {
        attempt_ids: Some(vec![attempt_id]),
        ..RecordFilter::default()
    };
    let attempts = cx.records(&thread_id, &[RecordField::Attempts], filter);
    records.attempts = attempts.await?.attempts;
    let Some(attempt) = records.attempts.first().cloned() else {
        return Ok(());
    };
    let item_runs = records.turn_items.iter().filter_map(TurnItem::run_id);
    let filter = RecordFilter {
        stop_run_ids: Some(
            std::iter::once(&attempt.run_id)
                .chain(item_runs)
                .cloned()
                .collect(),
        ),
        ..RecordFilter::default()
    };
    let runs = cx.records(&thread_id, &[RecordField::Runs], filter);
    records.runs = runs.await?.runs;
    let stopped = records.runs.iter().find(|run| run.id == attempt.run_id);
    let Some(stopped) = stopped.cloned() else {
        return Ok(());
    };
    if is_live_run(&stopped) && stopped.active_attempt_id.as_ref() != Some(&attempt.id) {
        return Ok(());
    }
    let now = cx.now();
    let mut cancellation: Option<CancelEffects> = None;
    if stopped.status == RunStatus::Running {
        let fields = [
            RecordField::Messages,
            RecordField::Nodes,
            RecordField::RuntimeRequests,
        ];
        let filter = RecordFilter {
            message_run_ids: Some(vec![stopped.id.clone()]),
            message_roles: Some(vec!["assistant"]),
            node_run_id: Some(stopped.id.clone()),
            omit_settled_leaf_nodes: true,
            runtime_request_statuses: Some(vec!["pending"]),
            ..RecordFilter::default()
        };
        let found = cx.records(&thread_id, &fields, filter).await?;
        let mut settlement = records.clone();
        settlement.messages = found.messages;
        settlement.nodes = found.nodes;
        settlement.runtime_requests = found.runtime_requests;
        cancellation = settle_interrupted_run(cx, command, &settlement, &turn, reason, now).await?;
    }
    // A new turn may have started since Stop; its work is not this Stop's.
    if (records.runs.iter()).any(|run| run.id != stopped.id && is_live_run(run)) {
        return Ok(());
    }
    let subagents = records.turn_items.iter().filter_map(|item| match item {
        TurnItem::Subagent(item) => Some(item.subagent_id.clone()),
        _ => None,
    });
    let filter = RecordFilter {
        node_ids: Some(subagents.collect()),
        ..RecordFilter::default()
    };
    let nodes = cx.records(&thread_id, &[RecordField::Nodes], filter);
    records.nodes = nodes.await?.nodes;
    settle_background_work(
        services,
        cx,
        command,
        &records,
        Some(provider_thread_id),
        stopped.ordinal,
        now,
    )
    .await?;
    cx.plan.cancel_effects = cancellation;
    Ok(())
}

/// Ends one native subagent the provider confirmed it stopped, and the turns of
/// its own thread. A worker started after the stop was asked is a new one.
async fn end_subagent(
    cx: &mut Decide<'_>,
    command: &Command,
    mut records: ThreadRecords,
    stopped: &SubagentStopped,
) -> Result<(), DispatchError> {
    let task = records.subagents.iter().find(|task| task.id == stopped.id);
    let Some(task) = task.cloned() else {
        return Ok(());
    };
    if task.origin != Origin::ProviderNative
        || !task.status.is_work_active()
        || task.started_at.is_some_and(|at| at > stopped.stopped_at)
    {
        return Ok(());
    }
    let outcome = &stopped.outcome;
    let status = serde_json::from_value(outcome["status"].clone());
    let completed_at = serde_json::from_value(outcome["completedAt"].clone());
    let (Ok(status), Ok(completed_at)) = (status, completed_at) else {
        return Err(failed(cx, command, "The subagent's outcome is not valid."));
    };
    let ending = Ending {
        status,
        completed_at,
        result: Some(outcome["result"].as_str().map(str::to_owned)),
    };
    let now = cx.now();
    let filter = RecordFilter {
        node_ids: Some(vec![stopped.id.clone()]),
        ..RecordFilter::default()
    };
    let nodes = cx.records(command.thread_id(), &[RecordField::Nodes], filter);
    records.nodes = nodes.await?.nodes;
    end_orphaned_native_subagent(cx, &records, &stopped.id, &ending, now);
    let Some(child) = &task.child_thread_id else {
        return Ok(());
    };
    let fields = [
        RecordField::Nodes,
        RecordField::ProviderTurns,
        RecordField::TurnItems,
    ];
    let filter = RecordFilter {
        turn_item_run_ids: Some(vec![None]),
        turn_item_statuses: Some(ACTIVE.to_vec()),
        ..RecordFilter::default()
    };
    let found = match cx.reads.thread_records(child, &fields, filter).await {
        Ok(found) => found,
        Err(ReadError::NotFound(_)) => return Ok(()),
        Err(error) => return Err(projection(child, error)),
    };
    let instance = &task.provider_instance_id;
    end_runless_root_turns(cx, child, instance, &found, &ending, now);
    Ok(())
}
