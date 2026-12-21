//! `run.interrupt` (`dispatchRunInterrupt`, `Orchestrator.ts:16265-16746`).
//!
//! A running turn gets an effect that tells the agent to stop; its own events
//! end the run. A run that has not reached the agent ends here, and so does one
//! whose process is gone.

use talia_contracts::{
    OrchestrationV2CommandRunInterrupt as RunInterrupt,
    OrchestrationV2ExecutionNodeStatus as NodeStatus,
    OrchestrationV2ProviderTurnStatus as TurnStatus,
    OrchestrationV2RunAttemptStatus as AttemptStatus,
    OrchestrationV2TurnItemRunInterruptResult as InterruptResult,
    OrchestrationV2TurnItemStatus as ItemStatus,
};
use talia_kernel::{
    CancelEffects, Decide, DispatchError, EffectRequest, PendingEffect, RecordFilter,
};
use talia_model::*;
use talia_rules::{CapabilityCheck, TurnItemFields, is_active_run};

use crate::Services;
use crate::background::{has_pending_work, pending_items, settle_background_work};
use crate::hold::{Request, dismiss_secret_requests, hold_stopped_thread};
use crate::settle::{capture, settle_interrupted_run};
use crate::support::*;

/// The input of the item that shows a worktree being prepared.
const PREPARING: &str = "Preparing workspace";

/// Plans one Stop of one run. `settled_is_fine`: a run that ended meanwhile has
/// nothing to stop (`allowAlreadySettled`).
pub(crate) async fn run_interrupt(
    services: &Services,
    cx: &mut Decide<'_>,
    command: &Command,
    interrupt: &RunInterrupt,
    settled_is_fine: bool,
) -> Result<(), DispatchError> {
    let thread_id = command.thread_id().clone();
    let run_id = &interrupt.run_id;
    let hold = value(&interrupt.hold_queue) == Some(&true);
    let reason = value(&interrupt.reason).map(String::as_str);

    let filter = RecordFilter {
        turn_item_types: Some(vec![
            "command_execution",
            "dynamic_tool",
            "subagent",
            "assistant_message",
            "reasoning",
        ]),
        turn_item_statuses: Some(vec!["pending", "running", "waiting"]),
        ..RecordFilter::default()
    };
    let items = cx.records(&thread_id, &[RecordField::TurnItems], filter);
    let items = items.await?.turn_items;
    // Still-open work can belong to an earlier run than the one Stop targets.
    let mut stop_runs = vec![run_id.clone()];
    stop_runs.extend(items.iter().filter_map(|item| item.run_id().cloned()));
    let filter = RecordFilter {
        stop_run_ids: Some(stop_runs),
        runtime_request_statuses: Some(vec!["pending"]),
        ..RecordFilter::default()
    };
    let fields = [
        RecordField::Runs,
        RecordField::ProviderThreads,
        RecordField::Attempts,
        RecordField::Subagents,
        RecordField::RuntimeRequests,
    ];
    let mut records = cx.records(&thread_id, &fields, filter).await?;
    records.turn_items = items;

    let run = records.runs.iter().find(|run| run.id == *run_id).cloned();
    let filter = RecordFilter {
        node_ids: Some(
            run.iter()
                .filter_map(|run| run.root_node_id.clone())
                .collect(),
        ),
        ..RecordFilter::default()
    };
    let nodes = cx.records(&thread_id, &[RecordField::Nodes], filter);
    let root = nodes.await?.nodes.into_iter().next();
    let provider_thread = run.as_ref().and_then(|run| {
        let id = run.provider_thread_id.as_ref()?;
        let threads = records.provider_threads.iter();
        { threads }.find(|thread| thread.id == *id).cloned()
    });
    let (Some(run), Some(root), Some(provider_thread)) = (run, root, provider_thread) else {
        return Err(not_interruptible(cx, command, run_id));
    };

    let mut attempts: Vec<RunAttemptId> = run.active_attempt_id.iter().cloned().collect();
    let of_run = records.attempts.iter().filter(|a| a.run_id == run.id);
    attempts.extend(of_run.map(|attempt| attempt.id.clone()));
    let filter = RecordFilter {
        provider_turn_attempt_ids: Some(attempts),
        ..RecordFilter::default()
    };
    let turns = cx.records(&thread_id, &[RecordField::ProviderTurns], filter);
    let turns = turns.await?.provider_turns;
    let latest = records.runs.iter().rev();
    let latest = { latest }.find(|found| found.status != RunStatus::Queued);
    let background =
        latest.is_some_and(|latest| latest.id == run.id) && has_pending_work(&run, &records);
    // A failed start has no provider turn. Background work still belongs to the
    // provider thread, so Stop reaches its latest accepted turn.
    let mut turn = turns
        .iter()
        .rev()
        .find(|turn| {
            turn.run_attempt_id == run.active_attempt_id
                && (run.status == RunStatus::Running
                    || turn.status == TurnStatus::Running
                    || background)
        })
        .cloned();
    if turn.is_none() && background {
        let filter = RecordFilter {
            provider_turn_thread_ids: Some(vec![provider_thread.id.clone()]),
            latest_provider_turn_only: true,
            ..RecordFilter::default()
        };
        let found = cx.records(&thread_id, &[RecordField::ProviderTurns], filter);
        turn = found.await?.provider_turns.into_iter().next();
    }
    let now = cx.now();

    let request = Request {
        run: &run,
        root: &root.id,
        provider_thread: &provider_thread.id,
        provider_turn: turn.as_ref().map(|turn| &turn.id),
        reason,
    };
    let ordinal = next_ordinal(cx, &thread_id, &records.turn_items).await?;
    let request = request.item(&thread_id, ordinal, now);
    let scope = Scope::of_run(command, &run, &root.id, now);

    let mut others = Vec::new();
    if background || hold {
        others = other_interrupts(services, cx, command, &records, &provider_thread.id).await?;
    }
    let stopping = Stopping {
        services,
        command,
        records: &records,
        run: &run,
        hold,
        reason,
        now,
    };

    let live = matches!(
        run.status,
        RunStatus::Preparing | RunStatus::Starting | RunStatus::Running
    );
    let Some(turn) = turn else {
        if !live {
            if settled_is_fine
                && !background
                && !is_active_run(&run)
                && run.status != RunStatus::Queued
            {
                return Ok(());
            }
            return Err(not_interruptible(cx, command, run_id));
        }
        let attempt = records.attempts.iter();
        let attempt = { attempt }.find(|a| Some(&a.id) == run.active_attempt_id.as_ref());
        let Some(attempt) = attempt else {
            let why = format!("Run {run_id} has no active attempt to interrupt.");
            return Err(failed(cx, command, why));
        };
        let result = TurnItem::RunInterruptResult(Box::new(InterruptResult {
            deferred_work: None,
            tool_non_execution_kind: None,
            tool_surface: None,
            tool_icon: None,
            tool_source: None,
            id: derive::run_signal_turn_item(&run.id, "interrupt-result"),
            thread_id: thread_id.clone(),
            run_id: Some(run.id.clone()),
            node_id: Some(root.id.clone()),
            provider_thread_id: Some(provider_thread.id.clone()),
            provider_turn_id: None,
            native_item_ref: None,
            parent_item_id: Some(request.id().clone()),
            ordinal: request.ordinal() + 1,
            status: ItemStatus::Interrupted,
            title: Some("Interrupted".to_owned()),
            started_at: Some(now),
            completed_at: Some(now),
            updated_at: now,
            r#type: Default::default(),
            message: "Run interrupted before provider start".to_owned(),
        }));
        scope.item(cx, request);
        scope.item(cx, result);
        let preparing = records.turn_items.iter().find(|item| {
            matches!(item, TurnItem::CommandExecution(command)
                if command.input == PREPARING)
                && item.run_id() == Some(&run.id)
                && item.status() == ItemStatus::Running
        });
        if let Some(preparing) = preparing {
            let mut ended = close(preparing, ItemStatus::Interrupted, now);
            if let TurnItem::CommandExecution(item) = &mut ended {
                item.title = Some("Workspace preparation interrupted".to_owned());
                let why = reason.unwrap_or("Interrupted before provider start");
                item.output = Some(Some(why.to_owned()));
            }
            scope.item(cx, ended);
        }
        let mut attempt = attempt.clone();
        attempt.status = AttemptStatus::Interrupted;
        attempt.completed_at = Some(now);
        scope.emit(cx, EventBody::RunAttemptUpdated(Box::new(attempt)));
        let mut node = root.clone();
        node.status = NodeStatus::Interrupted;
        node.completed_at = Some(now);
        scope.emit(cx, EventBody::NodeUpdated(Box::new(node)));
        let mut ended = run.clone();
        ended.status = RunStatus::Interrupted;
        ended.completed_at = Some(now);
        scope.emit(cx, EventBody::RunUpdated(Box::new(ended)));
        // Stop cancels a pending restart, so it must end the turn that restart
        // could not stop.
        let superseded = turns.iter().rev().find(|turn| {
            turn.status == TurnStatus::Running
                && records.attempts.iter().any(|attempt| {
                    Some(&attempt.id) == turn.run_attempt_id.as_ref() && attempt.run_id == run.id
                })
        });
        if let Some(turn) = superseded
            && let Some(effect) = interrupt_effect(services, command, &records, turn).await
            && !others
                .iter()
                .any(|other: &PendingEffect| other.id == effect.id)
        {
            others.push(effect);
        }
        stopping.stop_remaining_work(cx).await?;
        cx.plan.effects.append(&mut others);
        if let Some(scope_id) = &root.checkpoint_scope_id {
            cx.plan.effects.push(capture(&thread_id, &run.id, scope_id));
        }
        cx.plan.cancel_effects = Some(CancelEffects {
            thread_ids: Vec::new(),
            kinds: vec!["provider-turn.start", "provider-turn.restart"],
            reason: format!(
                "Run {} was interrupted before its provider turn started.",
                run.id
            ),
        });
        return Ok(());
    };

    let session = live_session(services, provider_thread.provider_session_id.as_ref()).await;
    let Some(session) = session else {
        scope.item(cx, request);
        stopping.stop_remaining_work(cx).await?;
        let attempt = records.attempts.iter();
        let attempt = { attempt }.find(|a| Some(&a.id) == turn.run_attempt_id.as_ref());
        let mut cancellation = None;
        if let Some(attempt) = attempt {
            let filter = RecordFilter {
                node_run_id: Some(attempt.run_id.clone()),
                message_run_ids: Some(vec![attempt.run_id.clone()]),
                omit_settled_leaf_nodes: true,
                ..RecordFilter::default()
            };
            let fields = [RecordField::Nodes, RecordField::Messages];
            let found = cx.records(&thread_id, &fields, filter).await?;
            let mut settlement = records.clone();
            settlement.nodes = found.nodes;
            settlement.messages = found.messages;
            cancellation =
                settle_interrupted_run(cx, command, &settlement, &turn, None, now).await?;
        }
        let subagents = records.turn_items.iter().filter_map(|item| match item {
            TurnItem::Subagent(item) => Some(item.subagent_id.clone()),
            _ => None,
        });
        let filter = RecordFilter {
            node_ids: Some(subagents.collect()),
            ..RecordFilter::default()
        };
        let found = cx.records(&thread_id, &[RecordField::Nodes], filter);
        let mut background = records.clone();
        background.nodes = found.await?.nodes;
        let stopped = Some(&provider_thread.id);
        settle_background_work(
            services,
            cx,
            command,
            &background,
            stopped,
            run.ordinal,
            now,
        )
        .await?;
        cx.plan.effects.append(&mut others);
        cx.plan.cancel_effects = cancellation;
        return Ok(());
    };
    let Some(session_id) = provider_thread.provider_session_id.clone() else {
        let why = format!(
            "Provider thread {} has no active provider session.",
            provider_thread.id
        );
        return Err(failed(cx, command, why));
    };
    let check = CapabilityCheck {
        command_id: command.command_id(),
        thread_id: &thread_id,
        provider_instance_id: &run.provider_instance_id,
        capabilities: &session.provider_session().capabilities,
    };
    check
        .ensure_interrupt()
        .map_err(|error| cx.fail(command, talia_kernel::cause(error)))?;
    scope.item(cx, request);
    stopping.stop_remaining_work(cx).await?;
    cx.effect(
        command,
        &format!("provider-turn.interrupt:{}", turn.id),
        EffectRequest::TurnInterrupt {
            provider_session_id: session_id,
            provider_thread_id: provider_thread.id.clone(),
            provider_turn_id: turn.id.clone(),
            subagent: None,
        },
    );
    cx.plan.effects.append(&mut others);
    Ok(())
}

fn not_interruptible(cx: &Decide<'_>, command: &Command, run_id: &RunId) -> DispatchError {
    failed(cx, command, format!("Run {run_id} is not interruptible."))
}

/// What a Stop does after the card that records it.
struct Stopping<'a> {
    services: &'a Services,
    command: &'a Command,
    records: &'a ThreadRecords,
    run: &'a Run,
    hold: bool,
    reason: Option<&'a str>,
    now: Timestamp,
}

impl Stopping<'_> {
    async fn stop_remaining_work(&self, cx: &mut Decide<'_>) -> Result<(), DispatchError> {
        if self.hold {
            hold_stopped_thread(
                self.services,
                cx,
                self.command,
                self.records,
                self.reason,
                self.now,
            )
            .await?;
        } else if let Some(delegation) = self.services.delegation.get() {
            delegation.parent_stopped(cx, self.command).await?;
        }
        dismiss_secret_requests(cx, self.command, self.run, self.now).await
    }
}

/// An interrupt for each other provider thread that still has background work,
/// at its latest turn with such work, so settlement covers all of it.
async fn other_interrupts(
    services: &Services,
    cx: &Decide<'_>,
    command: &Command,
    records: &ThreadRecords,
    stopped: &ProviderThreadId,
) -> Result<Vec<PendingEffect>, DispatchError> {
    let items: Vec<&TurnItem> = pending_items(&records.turn_items, &records.runs).collect();
    let turn_id = |item: &TurnItem| item_turn(item).cloned();
    let filter = RecordFilter {
        provider_turn_ids: Some(items.iter().filter_map(|item| turn_id(item)).collect()),
        ..RecordFilter::default()
    };
    let turns = cx.records(command.thread_id(), &[RecordField::ProviderTurns], filter);
    let turns = turns.await?.provider_turns;
    let ordinal = |item: &TurnItem| {
        let run = item.run_id();
        let run = run.and_then(|id| records.runs.iter().find(|run| run.id == *id));
        run.map_or(-1, |run| i64::try_from(run.ordinal).unwrap_or(i64::MAX))
    };
    let mut latest: Vec<(&ProviderTurn, i64)> = Vec::new();
    for item in items {
        let turn = turn_id(item).and_then(|id| turns.iter().find(|turn| turn.id == id));
        let Some(turn) = turn.filter(|turn| turn.provider_thread_id != *stopped) else {
            continue;
        };
        let at = ordinal(item);
        let known = latest
            .iter_mut()
            .find(|(found, _)| found.provider_thread_id == turn.provider_thread_id);
        match known {
            Some(known) if at > known.1 => *known = (turn, at),
            Some(_) => {}
            None => latest.push((turn, at)),
        }
    }
    let mut effects = Vec::new();
    for (turn, _) in latest {
        effects.extend(interrupt_effect(services, command, records, turn).await);
    }
    Ok(effects)
}

/// The effect that stops `turn`, if its provider thread has a live session.
async fn interrupt_effect(
    services: &Services,
    command: &Command,
    records: &ThreadRecords,
    turn: &ProviderTurn,
) -> Option<PendingEffect> {
    let owner = records.provider_threads.iter();
    let owner = { owner }.find(|thread| thread.id == turn.provider_thread_id)?;
    let session_id = owner.provider_session_id.clone()?;
    live_session(services, Some(&session_id)).await?;
    Some(PendingEffect {
        id: format!(
            "effect:{}:provider-turn.interrupt:{}",
            command.command_id(),
            turn.id
        ),
        command_id: command.command_id().clone(),
        thread_id: command.thread_id().clone(),
        request: EffectRequest::TurnInterrupt {
            provider_session_id: session_id,
            provider_thread_id: owner.id.clone(),
            provider_turn_id: turn.id.clone(),
            subagent: None,
        },
        available_at: None,
    })
}

/// The provider turn of an item that can run in the background.
fn item_turn(item: &TurnItem) -> Option<&ProviderTurnId> {
    match item {
        TurnItem::CommandExecution(item) => item.provider_turn_id.as_ref(),
        TurnItem::DynamicTool(item) => item.provider_turn_id.as_ref(),
        TurnItem::Subagent(item) => item.provider_turn_id.as_ref(),
        _ => None,
    }
}
