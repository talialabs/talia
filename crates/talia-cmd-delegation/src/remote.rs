//! `delegated_task.remote.*`: a task whose thread is in a linked environment
//! (`Orchestrator.ts:12273-12742`). Here it is a row, a node and a card like any
//! task's, without a child thread; `talia-peers` follows the thread there and
//! says how it ended.

use talia_contracts::{
    OrchestrationV2Actor as Actor, OrchestrationV2DelegatedCompletionTaskDelivery as TaskDelivery,
    OrchestrationV2DelegatedCompletionTaskDeliveryState as DeliveryState,
    OrchestrationV2ExecutionNodeStatus as NodeStatus,
    OrchestrationV2RemoteTaskChild as RemoteChild, OrchestrationV2SubagentCompletionWake as Wake,
    OrchestrationV2SubagentOrigin as Origin, OrchestrationV2SubagentStatus as TaskStatus,
    OrchestrationV2TurnItemStatus as ItemStatus, OrchestrationV2TurnItemSubagent as SubagentItem,
};
use talia_kernel::{Decide, DispatchError, RecordFilter, RemoteResult, cause};
use talia_model::*;
use talia_prims::js;
use talia_rules as rules;

use crate::complete::{TaskRecords, item_status, node_status, task_records};
use crate::plan::{self, ParentRecords, delivery_state};
use crate::records::{task_item, task_node};
use crate::request::next_ordinal;
use crate::support::{Records, Scope, current_turn, stop_reached, value};
use crate::wake::cancel_queued;

fn records<'a>(cx: &Decide<'a>) -> Records<'a> {
    Records {
        env: cx.env,
        reads: cx.reads,
    }
}

/// Upstream's scope of these events: the task's, without its agent, which does
/// not run here.
fn scope(task: &Subagent, now: Timestamp) -> Scope {
    let mut scope = Scope::of_task(task, now);
    scope.instance = None;
    scope
}

fn updated(cx: &mut Decide<'_>, task: Subagent, now: Timestamp) {
    let scope = scope(&task, now);
    cx.emit(scope.draft(EventBody::SubagentUpdated(Box::new(task))));
}

/// The start of a message that tells a parent of a question its task asked there
/// (`remoteQuestionMessagePrefix`).
fn question_prefix(task_id: &NodeId) -> String {
    let encoded = js::encode_uri_component(task_id.as_str());
    let task_id = encoded.unwrap_or_else(|_| task_id.to_string());
    format!("message:remote-question:{task_id}:")
}

/// Runs a command that `talia-peers` sends. The caller knows it is one.
pub(crate) async fn decide(
    cx: &mut Decide<'_>,
    command: &Command,
    sent: &InternalCommand,
) -> Result<(), DispatchError> {
    match sent {
        InternalCommand::DelegatedTaskRemoteRequest { .. } => request(cx, command, sent).await,
        InternalCommand::DelegatedTaskRemoteStart { task_id, .. } => {
            start(cx, command, task_id).await
        }
        InternalCommand::DelegatedTaskRemoteComplete { .. } => complete(cx, command, sent).await,
        InternalCommand::DelegatedTaskRemoteStop { task_id, .. } => {
            stop(cx, command, task_id).await
        }
        _ => {
            let why = format!("{} is not available on this server yet", command.kind());
            Err(cx.reject(command, why))
        }
    }
}

async fn request(
    cx: &mut Decide<'_>,
    command: &Command,
    sent: &InternalCommand,
) -> Result<(), DispatchError> {
    let InternalCommand::DelegatedTaskRemoteRequest {
        command_id,
        parent_thread_id,
        parent_run_id,
        parent_node_id,
        task: prompt,
        title,
        driver,
        model_selection,
        remote_child,
        completion_wake,
        queued,
    } = sent
    else {
        return Ok(());
    };
    let fields = [
        RecordField::Runs,
        RecordField::ProviderTurns,
        RecordField::Attempts,
        RecordField::Subagents,
    ];
    let parent = cx.records(parent_thread_id, &fields, RecordFilter::default());
    let parent = parent.await?;
    let run = parent.runs.iter().find(|run| run.id == *parent_run_id);
    // A follow-up to a finished task binds as one to a child here does.
    let follows_up = parent.subagents.iter().any(|task| {
        task.result.is_some()
            && value(&task.remote_child).is_some_and(|there| same_thread(there, remote_child))
    });
    let is_bound = |run: &&Run| match follows_up {
        true => rules::follow_up_owner_run(&parent.runs).is_some_and(|owner| owner.id == run.id),
        false => rules::is_active_run(run),
    };
    let run = run.filter(is_bound);
    let Some((run, root)) = run.and_then(|run| Some((run, run.root_node_id.as_ref()?))) else {
        let why = format!("Parent run {parent_run_id} is not active.");
        return Err(cx.fail(command, cause(why)));
    };
    if stop_reached(cx.reads, parent_thread_id, &run.id).await? {
        let why = format!("Parent run {parent_run_id} is stopping.");
        return Err(cx.fail(command, cause(why)));
    }

    let now = cx.now();
    let status = match queued {
        Some(true) => TaskStatus::Pending,
        _ => TaskStatus::Running,
    };
    let title = title.as_ref().map(ToString::to_string);
    // Upstream numbers an untitled task by the parent's tasks. A task is never
    // blank, so its text always makes the title.
    let shown = title.clone().unwrap_or_else(|| {
        rules::subagent_thread_title(&parent.thread.title, None, prompt.as_str(), 1)
    });
    let task = Subagent {
        id: derive::delegated_task_node(command_id),
        thread_id: parent_thread_id.clone(),
        run_id: Some(run.id.clone()),
        parent_node_id: parent_node_id.clone(),
        origin: Origin::AppOwned,
        created_by: Actor::Agent,
        driver: driver.clone(),
        provider_instance_id: model_selection.instance_id.clone(),
        provider_thread_id: None,
        child_thread_id: None,
        remote_child: Some(Some((**remote_child).clone())),
        remote_result_run_id: None,
        native_task_ref: None,
        prompt: prompt.to_string(),
        title,
        model: Some(model_selection.model.to_string()),
        model_selection: Some(Some(model_selection.clone())),
        executed_model: None,
        completion_wake: completion_wake.as_deref().map(|wake| {
            Some(match wake {
                "always" => Wake::Always,
                _ => Wake::SettledOnly,
            })
        }),
        completion_delivery: None,
        cancelled_run_id: None,
        status,
        parked: None,
        progress: None,
        workflow: None,
        result: None,
        started_at: Some(now),
        completed_at: None,
        updated_at: now,
        prompt_omitted: None,
        result_omitted: None,
    };
    let node = task_node(&task, root, node_status(status), now);
    let item = SubagentItem {
        provider_thread_id: run.provider_thread_id.clone(),
        provider_turn_id: current_turn(&parent, run),
        ordinal: next_ordinal(cx, parent_thread_id).await?,
        title: Some(shown),
        remote_child: task.remote_child.clone(),
        ..task_item(command_id, &task, item_status(status), now)
    };
    let scope = Scope::of_task(&task, now);
    cx.emit(scope.draft(EventBody::NodeUpdated(Box::new(node))));
    cx.emit(scope.draft(EventBody::SubagentUpdated(Box::new(task))));
    let item = EventBody::TurnItemUpdated(Box::new(TurnItem::Subagent(Box::new(item))));
    cx.emit(scope.draft(item));
    Ok(())
}

fn same_thread(one: &RemoteChild, other: &RemoteChild) -> bool {
    one.environment_id == other.environment_id && one.thread_id == other.thread_id
}

type Remote = (Subagent, RemoteChild);

/// The task of `task_id` with its node and card, if its thread is in a linked
/// environment.
async fn found(
    cx: &Decide<'_>,
    command: &Command,
    task_id: &NodeId,
) -> Result<(TaskRecords, Option<Remote>), DispatchError> {
    let mut found = task_records(&records(cx), command.thread_id(), task_id).await?;
    let task = found.task.take();
    let task = task.filter(|task| task.origin == Origin::AppOwned);
    let task = task.and_then(|task| {
        let there = value(&task.remote_child).cloned()?;
        Some((task, there))
    });
    Ok((found, task))
}

/// The queued run there that carries the task has started.
async fn start(
    cx: &mut Decide<'_>,
    command: &Command,
    task_id: &NodeId,
) -> Result<(), DispatchError> {
    let (records, task) = found(cx, command, task_id).await?;
    let is_pending = |task: &Subagent| task.status == TaskStatus::Pending && task.result.is_none();
    let Some((task, _)) = task.filter(|(task, _)| is_pending(task)) else {
        let parent = command.thread_id();
        let why =
            format!("Delegated task {task_id} is not a pending remote task of thread {parent}.");
        return Err(cx.fail(command, cause(why)));
    };
    let now = cx.now();
    let mut scope = scope(&task, now);
    let task = Subagent {
        status: TaskStatus::Running,
        updated_at: now,
        ..task
    };
    updated(cx, task, now);
    if let Some(node) = records.node {
        scope.run_id = node.run_id.clone();
        let node = Node {
            status: NodeStatus::Running,
            ..node
        };
        cx.emit(scope.draft(EventBody::NodeUpdated(Box::new(node))));
    }
    if let Some(TurnItem::Subagent(mut item)) = records.item {
        scope.run_id = item.run_id.clone();
        scope.node_id = item.node_id.clone();
        item.status = ItemStatus::Running;
        item.updated_at = now;
        let item = EventBody::TurnItemUpdated(Box::new(TurnItem::Subagent(item)));
        cx.emit(scope.draft(item));
    }
    Ok(())
}

/// The task has its result, but its parent was stopped or it was cancelled:
/// whatever still runs there is to be stopped.
async fn stop(
    cx: &mut Decide<'_>,
    command: &Command,
    task_id: &NodeId,
) -> Result<(), DispatchError> {
    let (_, task) = found(cx, command, task_id).await?;
    let Some((task, there)) = task.filter(|(task, _)| task.result.is_some()) else {
        let parent = command.thread_id();
        let why =
            format!("Delegated task {task_id} is not a finished remote task of thread {parent}.");
        return Err(cx.fail(command, cause(why)));
    };
    owe_stop(cx, task, there);
    Ok(())
}

/// The follower sends the stop and clears the mark (`emitRemoteStopOwed`).
fn owe_stop(cx: &mut Decide<'_>, task: Subagent, there: RemoteChild) {
    let now = cx.now();
    let there = RemoteChild {
        stopped_there: Some(Some(false)),
        stop_count: Some(Some(stops(&there) + 1)),
        ..there
    };
    let task = Subagent {
        remote_child: Some(Some(there)),
        updated_at: now,
        ..task
    };
    updated(cx, task, now);
}

fn stops(there: &RemoteChild) -> u64 {
    value(&there.stop_count).copied().unwrap_or(0)
}

/// The end of a task there, as the follower, a cancel or a Stop reports it.
async fn complete(
    cx: &mut Decide<'_>,
    command: &Command,
    sent: &InternalCommand,
) -> Result<(), DispatchError> {
    let InternalCommand::DelegatedTaskRemoteComplete {
        parent_thread_id,
        task_id,
        status,
        result,
        executed_model,
        remote_result_run_id,
        stopped_there,
        stop_count,
        ..
    } = sent
    else {
        return Ok(());
    };
    let (records, task) = found(cx, command, task_id).await?;
    let Some((task, there)) = task else {
        let why =
            format!("Delegated task {task_id} is not a remote task of thread {parent_thread_id}.");
        return Err(cx.fail(command, cause(why)));
    };
    let was_stopped = stopped_there.as_deref() == Some("stopped");
    // This is the answer to an earlier stop; another is owed since.
    if was_stopped && stop_count.unwrap_or(0) != stops(&there) {
        return Ok(());
    }
    let is_over_there = value(&there.stopped_there).copied();
    let remote_child = RemoteChild {
        stopped_there: match stopped_there {
            None => there.stopped_there,
            Some(_) => Some(Some(true)),
        },
        ..there.clone()
    };
    let now = cx.now();
    // The first result stands. A stop there after it is still recorded, but a run
    // that ended by itself does not settle a stop that is owed.
    if task.result.is_some() {
        if stopped_there.is_none() {
            owe_stop(cx, task, there);
            return Ok(());
        }
        let owes_stop = matches!(task.status, TaskStatus::Cancelled | TaskStatus::Interrupted)
            || is_over_there == Some(false);
        if is_over_there == Some(true) || (owes_stop && !was_stopped) {
            return Ok(());
        }
        let task = Subagent {
            remote_child: Some(Some(remote_child)),
            updated_at: now,
            ..task
        };
        updated(cx, task, now);
        return Ok(());
    }

    let status = match status {
        RemoteOutcome::Completed => TaskStatus::Completed,
        RemoteOutcome::Failed => TaskStatus::Failed,
        RemoteOutcome::Cancelled => TaskStatus::Cancelled,
        RemoteOutcome::Interrupted => TaskStatus::Interrupted,
    };
    // Who tells the parent of this answer is only certain under the parent's lock.
    let is_told = match remote_result_run_id {
        Some(run_id) => is_told_by_another(cx, parent_thread_id, &remote_child, run_id).await?,
        None => false,
    };
    let task = Subagent {
        remote_child: Some(Some(remote_child)),
        status,
        result: Some(result.clone()),
        remote_result_run_id: match remote_result_run_id {
            Some(run_id) => Some(Some(run_id.clone())),
            None => task.remote_result_run_id.clone(),
        },
        completion_delivery: match delivery_state(&task) {
            None if is_told => Some(Some(TaskDelivery {
                state: DeliveryState::Disposed,
                observed_by_run_id: None,
                shared_remote_result: Some(Some(Default::default())),
            })),
            _ => task.completion_delivery.clone(),
        },
        executed_model: match executed_model {
            Some(model) => Some(Some(model.clone())),
            None => task.executed_model.clone(),
        },
        completed_at: Some(now),
        updated_at: now,
        ..task
    };
    tell_parent(cx, &task, now).await?;

    let mut scope = scope(&task, now);
    if let Some(found) = records.node {
        scope.run_id = found.run_id.clone();
        let node = Node {
            status: node_status(status),
            completed_at: Some(now),
            ..found
        };
        cx.emit(scope.draft(EventBody::NodeUpdated(Box::new(node))));
    }
    if let Some(TurnItem::Subagent(mut card)) = records.item {
        scope.run_id = card.run_id.clone();
        scope.node_id = card.node_id.clone();
        card.status = item_status(status);
        card.result = Some(result.clone());
        card.completed_at = Some(now);
        card.updated_at = now;
        let card = EventBody::TurnItemUpdated(Box::new(TurnItem::Subagent(card)));
        cx.emit(scope.draft(card));
    }
    withdraw_questions(cx, &task, now).await
}

/// Promoted messages can give several tasks one answer; the first tells of it.
async fn is_told_by_another(
    cx: &Decide<'_>,
    parent: &ThreadId,
    there: &RemoteChild,
    run_id: &RunId,
) -> Result<bool, DispatchError> {
    let filter = RecordFilter {
        subagent_remote_result: Some(RemoteResult {
            environment_id: there.environment_id.to_string(),
            thread_id: there.thread_id.clone(),
            run_id: run_id.clone(),
            shared: false,
        }),
        ..RecordFilter::default()
    };
    let owner = cx.records(parent, &[RecordField::Subagents], filter);
    Ok(!owner.await?.subagents.is_empty())
}

/// The row of a finished task, and the wake that tells of it
/// (`emitRemoteTaskCompletion`).
async fn tell_parent(
    cx: &mut Decide<'_>,
    task: &Subagent,
    now: Timestamp,
) -> Result<(), DispatchError> {
    if delivery_state(task) == Some(DeliveryState::Disposed) {
        updated(cx, task.clone(), now);
        return Ok(());
    }
    let parent = ParentRecords::read(&records(cx), &task.thread_id, task).await?;
    let planned = plan::plan(&records(cx), &parent, task, task.clone(), now).await?;
    let instance = &parent.wake.thread.provider_instance_id;
    let events = plan::plan_events(&planned, instance, now);
    updated(cx, planned.task, now);
    for event in events {
        cx.emit(event);
    }
    Ok(())
}

/// With the task's end nobody waits for the answers to what it asked.
async fn withdraw_questions(
    cx: &mut Decide<'_>,
    task: &Subagent,
    now: Timestamp,
) -> Result<(), DispatchError> {
    let prefix = question_prefix(&task.id);
    let filter = RecordFilter {
        run_statuses: Some(vec![RunStatus::Queued]),
        ..RecordFilter::default()
    };
    let queued = cx.records(&task.thread_id, &[RecordField::Runs], filter);
    for run in queued.await?.runs {
        if run.status == RunStatus::Queued && run.user_message_id.as_str().starts_with(&prefix) {
            cancel_queued(cx, &run, now).await?;
        }
    }
    Ok(())
}
