//! The commands on a task's wake: whether it comes at all
//! (`delegated_task.wake-policy`), that the parent has the result already
//! (`delegated_task.completion-delivery.*`), and that the agent received it
//! (`notification.delivery.accept`).

use talia_contracts::{
    OrchestrationV2CommandDelegatedTaskCompletionDeliveryAcknowledge as Acknowledge,
    OrchestrationV2CommandDelegatedTaskWakePolicy as WakePolicy,
    OrchestrationV2CommandDelegatedTaskWakePolicyCompletionWake as WantedWake,
    OrchestrationV2ConversationMessageDelegatedCompletion as MessageWake,
    OrchestrationV2DelegatedCompletionCohort as Cohort,
    OrchestrationV2DelegatedCompletionDelivery as Delivery,
    OrchestrationV2DelegatedCompletionTaskDelivery as TaskDelivery,
    OrchestrationV2DelegatedCompletionTaskDeliveryState as DeliveryState,
    OrchestrationV2SubagentCompletionWake as Wake, OrchestrationV2SubagentOrigin as Origin,
};
use talia_kernel::{Decide, DispatchError, RecordFilter, SettledSubagents, cause};
use talia_model::*;
use talia_rules::{self as rules, TurnItemFields};

use crate::plan::{
    ParentRecords, Planned, cohort, delivery_state, in_state, is_away, is_open, plan, plan_events,
    wake_message_id,
};
use crate::support::{Records, Scope, of_command, value};

fn records<'a>(cx: &Decide<'a>) -> Records<'a> {
    Records {
        env: cx.env,
        reads: cx.reads,
    }
}

/// A task the app runs, by its id. The error is the command's.
async fn task(
    cx: &Decide<'_>,
    command: &Command,
    task_id: &NodeId,
) -> Result<Subagent, DispatchError> {
    let filter = RecordFilter {
        subagent_ids: Some(vec![task_id.clone()]),
        ..Default::default()
    };
    let parent_id = command.thread_id();
    let found = { cx.records(parent_id, &[RecordField::Subagents], filter) }.await?;
    let found = { found.subagents.into_iter() }.find(|task| task.origin == Origin::AppOwned);
    found.ok_or_else(|| {
        let why =
            format!("Delegated task {task_id} is not an app-owned task of thread {parent_id}.");
        cx.fail(command, cause(why))
    })
}

async fn run(
    cx: &Decide<'_>,
    thread_id: &ThreadId,
    run_id: Option<&RunId>,
) -> Result<Option<Run>, DispatchError> {
    let filter = RecordFilter {
        run_ids: Some(run_id.into_iter().cloned().collect()),
        ..Default::default()
    };
    let found = { cx.records(thread_id, &[RecordField::Runs], filter) }.await?;
    Ok(found.runs.into_iter().next())
}

/// Writes a plan and leaves the rest of the parent's run alone: its turn may be
/// writing it at the same time.
fn emit_plan(cx: &mut Decide<'_>, planned: Planned, instance: &ProviderInstanceId, now: Timestamp) {
    let events = plan_events(&planned, instance, now);
    let scope = Scope::of_task(&planned.task, now);
    cx.emit(scope.draft(EventBody::SubagentUpdated(Box::new(planned.task))));
    for event in events {
        cx.emit(event);
    }
    cx.plan.delegated_completion_only_run = planned.parent_run.map(|run| run.id);
}

/// `delegated_task.wake-policy` (`Orchestrator.ts:12746`).
pub(crate) async fn wake_policy(
    cx: &mut Decide<'_>,
    command: &Command,
    sent: &WakePolicy,
) -> Result<(), DispatchError> {
    let task = task(cx, command, &sent.task_id).await?;
    let wanted = match sent.completion_wake {
        WantedWake::Always => Wake::Always,
        WantedWake::SettledOnly => Wake::SettledOnly,
    };
    if value(&task.completion_wake) == Some(&wanted) {
        let why = format!(
            "Delegated task {} already wakes the parent with completionWake {}.",
            sent.task_id,
            wanted.as_str()
        );
        return Err(cx.fail(command, cause(why)));
    }
    let now = cx.now();
    let updated = Subagent {
        completion_wake: Some(Some(wanted)),
        updated_at: now,
        ..task
    };
    // The end of the parent's run has offered its wakes; one more would be a
    // second wake for the same result.
    let may_be_late =
        wanted == Wake::Always && rules::is_terminal_delegated_task_status(updated.status);
    let parent = ParentRecords::read(&records(cx), &sent.parent_thread_id, &updated).await?;
    let is_late = may_be_late && parent.run.as_ref().is_some_and(rules::is_live_run);
    let planned = match is_late {
        true => plan(&records(cx), &parent, &updated, updated.clone(), now).await?,
        false => Planned::unchanged(updated),
    };
    let instance = &parent.wake.thread.provider_instance_id;
    emit_plan(cx, planned, instance, now);
    Ok(())
}

/// Whose command this is, and how it leaves the task.
pub(crate) enum Resolution<'a> {
    Acknowledge(&'a Acknowledge),
    Dispose,
}

/// The parent has the result, or does not want it: it needs no wake for it
/// (`Orchestrator.ts:4426`).
pub(crate) async fn resolve(
    cx: &mut Decide<'_>,
    command: &Command,
    task_id: &NodeId,
    resolution: Resolution<'_>,
) -> Result<(), DispatchError> {
    let parent_id = command.thread_id();
    let task = task(cx, command, task_id).await?;
    let now = cx.now();
    let parent_run = run(cx, parent_id, task.run_id.as_ref()).await?;
    let scope = Scope::of_task(&task, now);
    let state = delivery_state(&task);
    let resolved = match resolution {
        Resolution::Acknowledge(sent) if sent.observed_by_run_id.is_none() => {
            return hand_back(cx, command, task, parent_run.as_ref(), now).await;
        }
        // A task whose answer was disposed of stays so: it must not become the
        // owner of a wake again.
        Resolution::Acknowledge(sent) if state != Some(DeliveryState::Disposed) => {
            Some(Some(TaskDelivery {
                state: DeliveryState::Acknowledged,
                observed_by_run_id: sent.observed_by_run_id.clone(),
                shared_remote_result: None,
            }))
        }
        _ => in_state(DeliveryState::Disposed),
    };
    // Two calls of the agent can observe the same result; the second succeeds and
    // changes nothing.
    let shares = value(&task.completion_delivery)
        .is_some_and(|delivery| value(&delivery.shared_remote_result).is_some());
    if state == value(&resolved).map(|delivery| delivery.state) && !shares {
        cx.emit(scope.draft(EventBody::SubagentUpdated(Box::new(task))));
        return Ok(());
    }
    let task = Subagent {
        completion_delivery: resolved,
        updated_at: now,
        ..task
    };
    let task_id = task.id.clone();
    cx.emit(scope.draft(EventBody::SubagentUpdated(Box::new(task))));
    match parent_run {
        Some(run) => withdraw(cx, run, &task_id, now).await,
        None => Ok(()),
    }
}

/// The wait for a task ended without its result: the parent needs a wake after
/// all, unless its turn goes on.
async fn hand_back(
    cx: &mut Decide<'_>,
    command: &Command,
    task: Subagent,
    parent_run: Option<&Run>,
    now: Timestamp,
) -> Result<(), DispatchError> {
    if !rules::is_terminal_delegated_task_status(task.status)
        || delivery_state(&task) != Some(DeliveryState::Pending)
        || parent_run.is_some_and(rules::is_live_run)
    {
        return Ok(());
    }
    let parent = ParentRecords::read(&records(cx), command.thread_id(), &task).await?;
    let planned = plan(&records(cx), &parent, &task, task.clone(), now).await;
    let planned = planned.map_err(|error| of_command(cx, command, error))?;
    if delivery_state(&planned.task) != Some(DeliveryState::Pending) {
        let instance = &parent.wake.thread.provider_instance_id;
        emit_plan(cx, planned, instance, now);
    }
    Ok(())
}

/// Takes a task out of the wake that names it. A wake that names nobody any more
/// is cancelled.
async fn withdraw(
    cx: &mut Decide<'_>,
    parent_run: Run,
    task_id: &NodeId,
    now: Timestamp,
) -> Result<(), DispatchError> {
    let parent_id = parent_run.thread_id.clone();
    let Some((owed, delivery)) = cohort(&parent_run).cloned().and_then(|cohort| {
        let delivery = cohort.delivery.clone()?;
        Some((cohort, delivery))
    }) else {
        return Ok(());
    };
    if !delivery.task_ids.contains(task_id) {
        return Ok(());
    }
    let filter = RecordFilter {
        message_roles: Some(vec!["user"]),
        message_ids: Some(vec![delivery.message_id.clone()]),
        ..Default::default()
    };
    let messages = { cx.records(&parent_id, &[RecordField::Messages], filter) }.await?;
    let message = messages.messages.into_iter().next();
    let wake_run = message.as_ref().and_then(|message| message.run_id.as_ref());
    let wake_run = run(cx, &parent_id, wake_run).await?;
    let mut left = delivery.task_ids.clone();
    left.retain(|id| id != task_id);
    let is_queued = |run: &Run| run.status == RunStatus::Queued;
    let is_over = left.is_empty() && wake_run.as_ref().is_none_or(is_queued);
    let updated = Run {
        delegated_completion: Some(Some(Cohort {
            delivery: (!is_over).then(|| Delivery {
                task_ids: left.clone(),
                ..delivery.clone()
            }),
            ..owed
        })),
        ..parent_run
    };
    let scope = Scope::of_run(&updated, now);
    let parent_run_id = updated.id.clone();
    cx.emit(scope.draft(EventBody::RunUpdated(Box::new(updated))));
    cx.plan.delegated_completion_only_run = Some(parent_run_id.clone());
    let Some(wake_run) = wake_run.filter(is_queued) else {
        return Ok(());
    };
    if left.is_empty() {
        return cancel_queued(cx, &wake_run, now).await;
    }
    let Some(mut message) = message else {
        return Ok(());
    };
    let filter = RecordFilter {
        subagent_ids: Some(left.clone()),
        ..Default::default()
    };
    let tasks = { cx.records(&parent_id, &[RecordField::Subagents], filter) }.await?;
    message.text = rules::delegated_completion_wake_detail(&left, &tasks.subagents);
    message.delegated_completion = Some(Some(MessageWake {
        parent_run_id,
        generation: delivery.generation,
        task_ids: left,
    }));
    message.updated_at = now;
    let scope = Scope::of_run(&wake_run, now);
    cx.emit(scope.draft(EventBody::MessageUpdated(Box::new(message))));
    Ok(())
}

pub(crate) async fn cancel_queued(
    cx: &mut Decide<'_>,
    run: &Run,
    now: Timestamp,
) -> Result<(), DispatchError> {
    let filter = RecordFilter {
        node_ids: Some(run.root_node_id.iter().cloned().collect()),
        attempt_ids: Some(run.active_attempt_id.iter().cloned().collect()),
        ..Default::default()
    };
    let fields = [RecordField::Nodes, RecordField::Attempts];
    let found = cx.records(&run.thread_id, &fields, filter).await?;
    for event in rules::queued_run_cancellation_events(&found, run, now) {
        cx.emit(event);
    }
    Ok(())
}

/// The agent received a wake: its tasks are delivered, and the next wake is made
/// for those that finished meanwhile (`Orchestrator.ts:18566`).
pub(crate) async fn accept(
    cx: &mut Decide<'_>,
    command: &Command,
    message_id: &MessageId,
) -> Result<(), DispatchError> {
    let thread_id = command.thread_id();
    let filter = RecordFilter {
        message_ids: Some(vec![message_id.clone()]),
        message_roles: Some(vec!["user"]),
        ..Default::default()
    };
    let found = { cx.records(thread_id, &[RecordField::Messages], filter) }.await?;
    let now = cx.now();
    let accepted = match found.messages.first() {
        // A wake whose run ended before the agent read it stays undelivered.
        Some(message) if is_wake(message) && !ended_unread(cx, message).await? => {
            accept_wake(cx, &found.thread, message, now).await?
        }
        _ => None,
    };
    match accepted {
        Some(run_id) => cx.plan.delegated_completion_only_run = Some(run_id),
        None => {
            let scope = Scope::new(thread_id, now);
            cx.emit(scope.draft(EventBody::ThreadMetadataUpdated(Box::new(found.thread))));
        }
    }
    Ok(())
}

fn is_wake(message: &Message) -> bool {
    value(&message.delegated_completion).is_some()
}

/// The turn this message started goes on with another input. If the message was a
/// wake, the agent has it (`Orchestrator.ts:8409`).
pub(crate) async fn landed(
    cx: &mut Decide<'_>,
    command: &Command,
    message_id: &MessageId,
) -> Result<(), DispatchError> {
    let filter = RecordFilter {
        message_ids: Some(vec![message_id.clone()]),
        message_roles: Some(vec!["user"]),
        ..Default::default()
    };
    let read = cx.records(command.thread_id(), &[RecordField::Messages], filter);
    let found = read.await?;
    let now = cx.now();
    if let Some(message) = found.messages.first().filter(|message| is_wake(message)) {
        accept_wake(cx, &found.thread, message, now).await?;
    }
    Ok(())
}

async fn ended_unread(cx: &Decide<'_>, message: &Message) -> Result<bool, DispatchError> {
    let host = run(cx, &message.thread_id, message.run_id.as_ref()).await?;
    let Some(host) = host.filter(crate::progress::is_terminal) else {
        return Ok(false);
    };
    let filter = RecordFilter {
        turn_item_run_ids: Some(vec![Some(host.id)]),
        turn_item_types: Some(vec!["notification"]),
        turn_item_statuses: Some(vec!["pending", "cancelled"]),
        ..Default::default()
    };
    let items = { cx.records(&message.thread_id, &[RecordField::TurnItems], filter) }.await?;
    let own = derive::user_turn_item(&message.id);
    Ok(items.turn_items.iter().any(|item| *item.id() == own))
}

/// `acceptDelegatedCompletionDelivery`: the run whose tasks the wake named. `None`
/// when this wake is not the one that is out.
async fn accept_wake(
    cx: &mut Decide<'_>,
    thread: &Thread,
    message: &Message,
    now: Timestamp,
) -> Result<Option<RunId>, DispatchError> {
    let Some(ownership) = value(&message.delegated_completion) else {
        return Ok(None);
    };
    let parent_run = run(cx, &thread.id, Some(&ownership.parent_run_id)).await?;
    let Some(parent_run) = parent_run.filter(is_open) else {
        return Ok(None);
    };
    let owed = cohort(&parent_run).cloned();
    let Some((owed, delivery)) = owed.and_then(|owed| {
        let delivery = owed.delivery.clone()?;
        let is_out =
            delivery.message_id == message.id && delivery.generation == ownership.generation;
        is_out.then_some((owed, delivery))
    }) else {
        return Ok(None);
    };
    let filter = RecordFilter {
        subagent_run_ids: Some(vec![parent_run.id.clone()]),
        omit_settled_subagents: SettledSubagents::Omit,
        ..Default::default()
    };
    let tasks = { cx.records(&thread.id, &[RecordField::Subagents], filter) }.await?;
    let parent_is_live = rules::is_live_run(&parent_run);
    let is_next = |task: &Subagent| {
        !is_away(thread)
            && task.origin == Origin::AppOwned
            && delivery_state(task) == Some(DeliveryState::Pending)
            && rules::is_terminal_delegated_task_status(task.status)
            && (!parent_is_live || value(&task.completion_wake) == Some(&Wake::Always))
    };
    let next: Vec<NodeId> = { tasks.subagents.iter() }
        .filter(|task| is_next(task))
        .map(|task| task.id.clone())
        .collect();
    let next_delivery = match next.is_empty() {
        true => None,
        false => Some(Delivery {
            generation: owed.next_generation,
            message_id: wake_message_id(&records(cx), &thread.id).await?,
            task_ids: next.clone(),
        }),
    };
    for task in tasks.subagents {
        let was_claimed = delivery_state(&task) == Some(DeliveryState::Claimed);
        let state = if next.contains(&task.id) {
            DeliveryState::Claimed
        } else if was_claimed && delivery.task_ids.contains(&task.id) {
            DeliveryState::Delivered
        } else {
            continue;
        };
        let task = Subagent {
            completion_delivery: in_state(state),
            updated_at: now,
            ..task
        };
        let scope = Scope::of_task(&task, now);
        cx.emit(scope.draft(EventBody::SubagentUpdated(Box::new(task))));
    }
    let mut scope = Scope::of_run(&parent_run, now);
    scope.node_id = None;
    let run = Run {
        delegated_completion: Some(Some(Cohort {
            next_generation: owed.next_generation + u64::from(next_delivery.is_some()),
            delivery: next_delivery,
            ..owed
        })),
        ..parent_run
    };
    let run_id = run.id.clone();
    cx.emit(scope.draft(EventBody::RunUpdated(Box::new(run))));
    Ok(Some(run_id))
}
