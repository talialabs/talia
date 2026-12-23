//! `subagent.stop`: Stop on one subagent (`dispatchSubagentStop`,
//! `Orchestrator.ts:16146-16263`, and `writeAppOwnedTask`, `16749`).
//!
//! A task of the app's own that nothing runs any more is cancelled here. One
//! that works in a run of its thread is left to the Stop of that thread, which
//! the web app sends next. A subagent that `claude` started is stopped by an
//! effect that tells it so.

use talia_contracts::{
    OrchestrationV2AppThreadForkedFrom as ForkedFrom,
    OrchestrationV2CommandSubagentStop as SubagentStop,
    OrchestrationV2ExecutionNodeStatus as NodeStatus, OrchestrationV2NativeRefStrength as Strength,
    OrchestrationV2SubagentOrigin as Origin, OrchestrationV2SubagentStatus as TaskStatus,
    OrchestrationV2TurnItemStatus as ItemStatus,
};
use talia_kernel::{Decide, DispatchError, EffectRequest, ReadError, RecordFilter, SubagentTarget};
use talia_model::*;
use talia_rules::WorkStatus;

use crate::support::{failed, projection, value};

pub(crate) async fn stop(
    cx: &mut Decide<'_>,
    command: &Command,
    sent: &SubagentStop,
) -> Result<(), DispatchError> {
    let fields = [
        RecordField::Runs,
        RecordField::Subagents,
        RecordField::ProviderThreads,
        RecordField::ProviderTurns,
    ];
    let thread_id = command.thread_id();
    let records = cx
        .records(thread_id, &fields, RecordFilter::default())
        .await?;
    let task = records
        .subagents
        .iter()
        .find(|task| task.id == sent.subagent_id && task.run_id.as_ref() == Some(&sent.run_id));
    let Some(task) = task else {
        return Err(failed(cx, command, NOT_STOPPABLE));
    };
    if task.origin == Origin::AppOwned
        && let Some(child) = &task.child_thread_id
    {
        return stop_own(cx, command, sent, task, child).await;
    }
    let native = task.native_task_ref.as_ref().and_then(|reference| {
        (reference.strength == Strength::Strong).then_some(reference.native_id.as_ref())?
    });
    let (Origin::ProviderNative, "claudeAgent", Some(native)) =
        (task.origin, task.driver.as_str(), native)
    else {
        return Err(failed(cx, command, NOT_STOPPABLE));
    };
    if !matches!(
        task.status,
        TaskStatus::Pending | TaskStatus::Running | TaskStatus::Waiting
    ) {
        return Ok(());
    }
    let run = records.runs.iter().find(|run| run.id == sent.run_id);
    let thread = run.and_then(|run| {
        let mut threads = records.provider_threads.iter();
        threads.find(|thread| Some(&thread.id) == run.provider_thread_id.as_ref())
    });
    let turn = thread.and_then(|thread| {
        let mut turns = records.provider_turns.iter();
        turns.rfind(|turn| turn.provider_thread_id == thread.id)
    });
    let owner = thread.zip(turn).and_then(|(thread, turn)| {
        let session = thread.provider_session_id.as_ref()?;
        let same = thread.driver == task.driver
            && thread.provider_instance_id == task.provider_instance_id;
        same.then_some((session, thread, turn))
    });
    let Some((session, thread, turn)) = owner else {
        let why = "The requested native subagent has no owning provider session.";
        return Err(failed(cx, command, why));
    };
    let now = cx.now();
    let mut updated = task.clone();
    updated.updated_at = now;
    let body = EventBody::SubagentUpdated(Box::new(updated));
    let draft = EventDraft::new(thread_id.clone(), now, body)
        .run(sent.run_id.clone())
        .node(task.id.clone())
        .instance(task.provider_instance_id.clone());
    cx.emit(draft);
    let request = EffectRequest::TurnInterrupt {
        provider_session_id: session.clone(),
        provider_thread_id: thread.id.clone(),
        provider_turn_id: turn.id.clone(),
        subagent: Some(SubagentTarget {
            id: task.id.clone(),
            native_task_id: native.to_string(),
        }),
    };
    cx.effect(command, &format!("subagent.stop:{}", task.id), request);
    Ok(())
}

const NOT_STOPPABLE: &str = "The requested native subagent cannot be stopped on this run.";

/// User Stop cancels a task without a run of its own in the child thread,
/// unless it is the child's first task: results of a bound run may still
/// arrive, and the next Stop of the child interrupts it. A task that has ended
/// is written again, for clients with an old copy.
async fn stop_own(
    cx: &mut Decide<'_>,
    command: &Command,
    sent: &SubagentStop,
    task: &Subagent,
    child_id: &ThreadId,
) -> Result<(), DispatchError> {
    let fields = [RecordField::Runs];
    let child = cx
        .reads
        .thread_records(child_id, &fields, RecordFilter::default());
    let child = match child.await {
        Ok(child) => Some(child),
        Err(ReadError::NotFound(_)) => None,
        Err(error) => return Err(projection(child_id, error)),
    };
    let active = task.status.is_work_active();
    let works = child.is_some_and(|child| {
        matches!(&child.thread.forked_from, Some(ForkedFrom::Node(from)) if from.node_id == task.id)
            || (child.runs.iter()).any(|run| value(&run.delegated_task_id) == Some(&task.id))
    });
    if active && works {
        return Ok(());
    }
    let filter = RecordFilter {
        turn_item_types: Some(vec!["subagent"]),
        turn_item_run_ids: Some(vec![Some(sent.run_id.clone())]),
        omit_settled_leaf_nodes: true,
        ..Default::default()
    };
    let fields = [RecordField::Nodes, RecordField::TurnItems];
    let records = cx.records(command.thread_id(), &fields, filter).await?;
    let now = cx.now();
    let task = match active {
        true => talia_rules::cancelled_app_owned_task(task, now),
        false => task.clone(),
    };
    let (nodes, items) = (&records.nodes, &records.turn_items);
    write_own(cx, command.thread_id(), &task, nodes, items, now);
    Ok(())
}

/// `writeAppOwnedTask`: only ever ends a task nothing runs, so none of this is
/// activity of the thread.
pub(crate) fn write_own(
    cx: &mut Decide<'_>,
    thread_id: &ThreadId,
    task: &Subagent,
    nodes: &[Node],
    turn_items: &[TurnItem],
    now: Timestamp,
) {
    let mut emit = |body: EventBody, node: &NodeId| {
        let mut draft = EventDraft::new(thread_id.clone(), now, body).node(node.clone());
        draft.cleanup = true;
        cx.emit(draft);
    };
    let body = EventBody::SubagentUpdated(Box::new(task.clone()));
    emit(body, &task.id);
    if let Some(node) = nodes.iter().find(|node| node.id == task.id) {
        let mut node = node.clone();
        node.status = node_status(task.status);
        node.completed_at = task.completed_at;
        let id = node.id.clone();
        emit(EventBody::NodeUpdated(Box::new(node)), &id);
    }
    for item in turn_items {
        let TurnItem::Subagent(of) = item else {
            continue;
        };
        if of.subagent_id != task.id {
            continue;
        }
        let mut of = of.clone();
        of.status = item_status(task.status);
        of.completed_at = task.completed_at;
        of.updated_at = now;
        emit(
            EventBody::TurnItemUpdated(Box::new(TurnItem::Subagent(of))),
            &task.id,
        );
    }
}

fn node_status(status: TaskStatus) -> NodeStatus {
    match status {
        TaskStatus::Pending => NodeStatus::Pending,
        TaskStatus::Running => NodeStatus::Running,
        TaskStatus::Waiting => NodeStatus::Waiting,
        TaskStatus::Idle => NodeStatus::Idle,
        TaskStatus::Completed => NodeStatus::Completed,
        TaskStatus::Interrupted => NodeStatus::Interrupted,
        TaskStatus::Failed => NodeStatus::Failed,
        TaskStatus::Cancelled => NodeStatus::Cancelled,
    }
}

fn item_status(status: TaskStatus) -> ItemStatus {
    match status {
        TaskStatus::Pending => ItemStatus::Pending,
        TaskStatus::Running => ItemStatus::Running,
        TaskStatus::Waiting => ItemStatus::Waiting,
        TaskStatus::Idle => ItemStatus::Idle,
        TaskStatus::Completed => ItemStatus::Completed,
        TaskStatus::Interrupted => ItemStatus::Interrupted,
        TaskStatus::Failed => ItemStatus::Failed,
        TaskStatus::Cancelled => ItemStatus::Cancelled,
    }
}
