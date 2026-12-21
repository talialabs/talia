//! Ending a run whose agent cannot be told to stop (`settleInterruptedRun`,
//! `Orchestrator.ts:15464-15668`, and
//! `cascadeTerminalizeRunOwnedSubagents`, `RunExecutionService.ts:239-343`).

use talia_contracts::{
    OrchestrationV2ExecutionNodeStatus as NodeStatus,
    OrchestrationV2ProviderThreadStatus as ProviderThreadStatus,
    OrchestrationV2ProviderTurnStatus as TurnStatus,
    OrchestrationV2RunAttemptStatus as AttemptStatus,
    OrchestrationV2RuntimeRequestResponseCapability as Capability,
    OrchestrationV2RuntimeRequestResponseCapabilityNotResumable as NotResumable,
    OrchestrationV2RuntimeRequestStatus as RequestStatus, OrchestrationV2SubagentOrigin as Origin,
    OrchestrationV2SubagentStatus as SubagentStatus,
    OrchestrationV2TurnItemRunInterruptResult as InterruptResult,
    OrchestrationV2TurnItemStatus as ItemStatus,
};
use talia_kernel::{
    CancelEffects, Decide, DispatchError, EffectRequest, PendingEffect, RecordFilter,
};
use talia_model::*;
use talia_rules::{TurnItemFields, WorkStatus};

use crate::support::*;

const STOPPED_BY_PROVIDER: &str = "Stopped by the provider";

/// Ends a running run without its agent. Returns the effects to cancel, or
/// `None` when the run is not in a state to settle.
pub(crate) async fn settle_interrupted_run(
    cx: &mut Decide<'_>,
    command: &Command,
    records: &ThreadRecords,
    turn: &ProviderTurn,
    stop_reason: Option<&str>,
    now: Timestamp,
) -> Result<Option<CancelEffects>, DispatchError> {
    let attempt = records.attempts.iter();
    let attempt = { attempt }.find(|attempt| Some(&attempt.id) == turn.run_attempt_id.as_ref());
    let run = attempt.and_then(|attempt| records.runs.iter().find(|run| run.id == attempt.run_id));
    let root = run.and_then(|run| {
        let nodes = records.nodes.iter();
        { nodes }.find(|node| Some(&node.id) == run.root_node_id.as_ref())
    });
    let (Some(attempt), Some(run), Some(root)) = (attempt, run, root) else {
        return Ok(None);
    };
    if run.active_attempt_id.as_ref() != Some(&attempt.id)
        || run.status != RunStatus::Running
        || attempt.status == AttemptStatus::Pending
    {
        return Ok(None);
    }
    let base = Scope::of_run(command, run, &root.id, now);
    if turn.status == TurnStatus::Running {
        let mut turn = turn.clone();
        turn.status = TurnStatus::Interrupted;
        turn.completed_at = Some(now);
        base.emit(cx, EventBody::ProviderTurnUpdated(Box::new(turn)));
    }
    // An attempt that already ended keeps its status; only its run was left running.
    if attempt.status == AttemptStatus::Running {
        let mut attempt = attempt.clone();
        attempt.status = AttemptStatus::Interrupted;
        attempt.completed_at = Some(now);
        base.emit(cx, EventBody::RunAttemptUpdated(Box::new(attempt)));
    }
    let provider_thread = records.provider_threads.iter();
    let provider_thread = { provider_thread }.find(|found| found.id == turn.provider_thread_id);
    if let Some(found) = provider_thread
        && found.status == ProviderThreadStatus::Active
        && found.last_run_ordinal == Some(run.ordinal)
    {
        let mut idle = found.clone();
        idle.status = ProviderThreadStatus::Idle;
        idle.updated_at = now;
        base.emit(cx, EventBody::ProviderThreadUpdated(Box::new(idle)));
    }
    for message in &records.messages {
        if message.run_id.as_ref() != Some(&run.id) || !message.streaming {
            continue;
        }
        let mut scope = base.clone();
        if message.node_id.is_some() {
            scope.node_id = message.node_id.clone();
        }
        let mut message = message.clone();
        message.streaming = false;
        message.updated_at = now;
        scope.emit(cx, EventBody::MessageUpdated(Box::new(message)));
    }
    // Callers load only tool and message items; the request cards close with the
    // requests below.
    let filter = RecordFilter {
        turn_item_types: Some(vec!["approval_request", "user_input_request"]),
        turn_item_run_ids: Some(vec![Some(run.id.clone())]),
        turn_item_statuses: Some(vec!["waiting"]),
        ..RecordFilter::default()
    };
    let cards = cx.records(&run.thread_id, &[RecordField::TurnItems], filter);
    let cards = cards.await?.turn_items;
    cascade(cx, records, run, &cards, now);
    for request in &records.runtime_requests {
        let on_run = records
            .nodes
            .iter()
            .any(|node| node.id == request.node_id && node.run_id.as_ref() == Some(&run.id));
        if request.status != RequestStatus::Pending || !on_run {
            continue;
        }
        let mut cancelled = request.clone();
        cancelled.status = RequestStatus::Cancelled;
        cancelled.resolved_at = Some(now);
        cancelled.response_capability = Capability::NotResumable(NotResumable {
            r#type: Default::default(),
            reason: "The run was interrupted.".to_owned(),
        });
        let scope = base.clone().node(Some(&request.node_id));
        scope.emit(cx, EventBody::RuntimeRequestUpdated(Box::new(cancelled)));
    }
    if let Some(provider_thread) = provider_thread {
        let reason = match stop_reason {
            Some(reason) => Some(reason.to_owned()),
            None => interrupt_reason(cx, command, &run.id).await?,
        };
        base.item(cx, result_item(run, root, provider_thread, reason, now));
    }
    let mut ended = run.clone();
    ended.delegated_completion = None;
    ended.status = RunStatus::Interrupted;
    ended.completed_at = Some(now);
    base.emit(cx, EventBody::RunUpdated(Box::new(ended)));
    if let Some(scope_id) = &root.checkpoint_scope_id {
        cx.plan
            .effects
            .push(capture(command.thread_id(), &run.id, scope_id));
    }
    // A provider that never sent a terminal event may never answer its steers
    // either. They are retired with the run, so its checkpoint and the next send
    // can start.
    Ok(Some(CancelEffects {
        thread_ids: Vec::new(),
        kinds: vec!["provider-turn.steer"],
        reason: format!("Run {} was interrupted during steer delivery.", run.id),
    }))
}

/// The checkpoint a run that ended here still has to capture.
pub(crate) fn capture(
    thread_id: &ThreadId,
    run_id: &RunId,
    scope_id: &CheckpointScopeId,
) -> PendingEffect {
    let id = format!("effect:checkpoint.capture:{run_id}");
    PendingEffect {
        command_id: CommandId::new(format!("command:{id}")).expect("the id has a prefix"),
        id,
        thread_id: thread_id.clone(),
        request: EffectRequest::CheckpointCapture {
            run_id: run_id.clone(),
            scope_id: scope_id.clone(),
        },
        available_at: None,
    }
}

/// What the run's Stop was for (`runInterruptReason`).
async fn interrupt_reason(
    cx: &Decide<'_>,
    command: &Command,
    run_id: &RunId,
) -> Result<Option<String>, DispatchError> {
    let request = |item: &TurnItem| match item {
        TurnItem::RunInterruptRequest(found) if found.run_id.as_ref() == Some(run_id) => {
            Some(found.message.clone())
        }
        _ => None,
    };
    if let Some(reason) = planned_items(cx).rev().find_map(request) {
        return Ok(Some(reason));
    }
    let filter = RecordFilter {
        turn_item_types: Some(vec!["run_interrupt_request"]),
        turn_item_statuses: Some(vec!["completed"]),
        turn_item_run_ids: Some(vec![Some(run_id.clone())]),
        ..RecordFilter::default()
    };
    let stored = cx.records(command.thread_id(), &[RecordField::TurnItems], filter);
    Ok(stored.await?.turn_items.iter().find_map(request))
}

/// `makeInterruptResultTurnItem` (`runInterruptResult.ts`).
fn result_item(
    run: &Run,
    root: &Node,
    provider_thread: &ProviderThread,
    reason: Option<String>,
    now: Timestamp,
) -> TurnItem {
    TurnItem::RunInterruptResult(Box::new(InterruptResult {
        deferred_work: None,
        tool_non_execution_kind: None,
        tool_surface: None,
        tool_icon: None,
        tool_source: None,
        id: derive::run_signal_turn_item(&run.id, "interrupt-result"),
        thread_id: run.thread_id.clone(),
        run_id: Some(run.id.clone()),
        node_id: Some(root.id.clone()),
        provider_thread_id: Some(provider_thread.id.clone()),
        provider_turn_id: root.provider_turn_id.clone(),
        native_item_ref: None,
        parent_item_id: Some(derive::run_signal_turn_item(&run.id, "interrupt-request")),
        ordinal: run.ordinal * 100 + 98,
        status: ItemStatus::Interrupted,
        title: Some("Interrupted".to_owned()),
        started_at: Some(now),
        completed_at: Some(now),
        updated_at: now,
        r#type: Default::default(),
        message: reason.unwrap_or_else(|| STOPPED_BY_PROVIDER.to_owned()),
    }))
}

/// Ends the subagents, nodes and child items a run owns. `records` holds the
/// run's nodes and open message items, `cards` its open request cards.
fn cascade(
    cx: &mut Decide<'_>,
    records: &ThreadRecords,
    run: &Run,
    cards: &[TurnItem],
    now: Timestamp,
) {
    let delegated: Vec<&NodeId> = (records.subagents.iter())
        .filter(|task| task.origin == Origin::AppOwned)
        .map(|task| &task.id)
        .collect();
    let subagents: Vec<&Subagent> = (records.subagents.iter())
        .filter(|task| task.run_id.as_ref() == Some(&run.id) && task.origin != Origin::AppOwned)
        .collect();
    let nodes: Vec<&Node> = (records.nodes.iter())
        .filter(|node| node.run_id.as_ref() == Some(&run.id) && !delegated.contains(&&node.id))
        .collect();
    let mut threads: Vec<&ThreadId> = vec![&run.thread_id];
    threads.extend(
        subagents
            .iter()
            .filter_map(|task| task.child_thread_id.as_ref()),
    );

    let mut keys: Vec<&NodeId> = subagents.iter().map(|task| &task.id).collect();
    for node in &nodes {
        if !keys.contains(&&node.id) {
            keys.push(&node.id);
        }
    }
    for key in keys {
        if let Some(task) = subagents.iter().find(|task| task.id == *key)
            && task.status.is_work_active()
        {
            let mut ended = (*task).clone();
            ended.status = SubagentStatus::Interrupted;
            ended.completed_at = Some(now);
            ended.updated_at = now;
            let scope = Scope::new(task.thread_id.clone(), now)
                .run(Some(&run.id))
                .node(Some(&task.id))
                .driver(Some(&task.driver))
                .instance(Some(&task.provider_instance_id));
            scope.emit(cx, EventBody::SubagentUpdated(Box::new(ended)));
        }
        let open = |node: &&&Node| {
            node.id == *key
                && ((node.thread_id == run.thread_id && node.run_id.as_ref() == Some(&run.id))
                    || threads.contains(&&node.thread_id))
                && node.status.is_work_active()
        };
        if let Some(node) = nodes.iter().find(open) {
            let mut ended = (*node).clone();
            ended.status = NodeStatus::Interrupted;
            ended.completed_at = Some(now);
            let scope = Scope::new(node.thread_id.clone(), now)
                .run(node.run_id.as_ref().or(Some(&run.id)))
                .node(Some(&node.id))
                .instance(Some(&run.provider_instance_id));
            scope.emit(cx, EventBody::NodeUpdated(Box::new(ended)));
        }
    }
    let messages = records.turn_items.iter().filter(|item| {
        item.run_id() == Some(&run.id)
            && matches!(item, TurnItem::AssistantMessage(_) | TurnItem::Reasoning(_))
    });
    for item in messages.chain(cards) {
        if !threads.contains(&item.thread_id()) || !item.status().is_work_active() {
            continue;
        }
        let scope = Scope::new(item.thread_id().clone(), now)
            .run(item.run_id().or(Some(&run.id)))
            .node(item.node_id())
            .instance(Some(&run.provider_instance_id));
        let mut ended = close(item, ItemStatus::Interrupted, now);
        stop_streaming(&mut ended);
        scope.item(cx, ended);
    }
}
