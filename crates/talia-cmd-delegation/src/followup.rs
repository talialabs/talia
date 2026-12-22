//! A message to a child that has given its result is a new task of the parent,
//! which is woken by the answer (`recordSubagentFollowup`,
//! `Orchestrator.ts:11858`).

use std::collections::HashSet;

use talia_contracts::{
    OrchestrationV2Actor as Actor, OrchestrationV2AppThreadForkedFrom as ForkedFrom,
    OrchestrationV2AppThreadLineageRelationshipToParent as Relationship,
    OrchestrationV2CommandMessageDispatch as MessageCommand,
    OrchestrationV2DelegatedCompletionCohort as Cohort,
    OrchestrationV2DelegatedCompletionCohortDisposition as Disposition,
    OrchestrationV2DelegatedCompletionTaskDeliveryState as DeliveryState,
    OrchestrationV2ExecutionNodeStatus as NodeStatus,
    OrchestrationV2SubagentCompletionWake as Wake, OrchestrationV2SubagentOrigin as Origin,
    OrchestrationV2SubagentStatus as TaskStatus, OrchestrationV2TurnItemStatus as ItemStatus,
    OrchestrationV2TurnItemSubagent as SubagentItem, lit,
};
use talia_kernel::{Decide, DispatchError, RecordFilter};
use talia_model::*;
use talia_rules as rules;

use crate::Services;
use crate::plan::{cohort, in_state};
use crate::progress::pending_tasks;
use crate::records::{task_item, task_node};
use crate::request::next_ordinal;
use crate::support::{Scope, adapter, current_turn, run_provider_records, value};

pub(crate) async fn message_sent(
    services: &Services,
    cx: &mut Decide<'_>,
    command: &Command,
    sent: &MessageCommand,
) -> Result<(), DispatchError> {
    if !rules::may_start_subagent_followup(sent) {
        return Ok(());
    }
    let Some((run, now)) = started_run(cx, sent).await? else {
        return Ok(());
    };
    let child = { cx.records(&sent.thread_id, &[], RecordFilter::default()) }.await?;
    let child = child.thread;
    // Any thread's message, a sibling's too, is work the parent waits for. A run
    // the child queues for itself continues the task it has.
    let own_message = value(&sent.notification).is_none()
        && sent.created_by != Actor::User
        && value(&sent.usage_limit_continuation_of_run_id).is_none()
        && value(&sent.sender_thread_id) == Some(&child.id);
    let (Some(parent_id), Some(Relationship::Subagent), false) = (
        &child.lineage.parent_thread_id,
        child.lineage.relationship_to_parent,
        own_message,
    ) else {
        return Ok(());
    };
    if value(&run.delegated_task_id).is_some() {
        return Ok(());
    }
    let latest = match value(&sent.notification) {
        Some(_) => continued_task(cx, &run).await?,
        None => None,
    };
    let first = match &child.forked_from {
        Some(ForkedFrom::Node(from)) => Some(&from.node_id),
        _ => None,
    };
    let filter = RecordFilter {
        // Every run that can own the task, so that a long history stays unread.
        run_statuses: Some(vec![
            RunStatus::Preparing,
            RunStatus::Starting,
            RunStatus::Running,
            RunStatus::Waiting,
        ]),
        include_latest_executed_run: true,
        subagent_ids: Some(first.into_iter().chain(&latest).cloned().collect()),
        ..Default::default()
    };
    let fields = [RecordField::Runs, RecordField::Subagents];
    let parent = cx.records(parent_id, &fields, filter).await?;
    let task_of_child = |id: Option<&NodeId>| {
        let mut tasks = parent.subagents.iter();
        tasks.find(|task| {
            Some(&task.id) == id
                && task.origin == Origin::AppOwned
                && task.child_thread_id.as_ref() == Some(&child.id)
        })
    };
    let Some(original) = task_of_child(first).filter(|task| task.result.is_some()) else {
        return Ok(());
    };
    let mut child_scope = Scope::new(&child.id, now);
    child_scope.run_id = Some(run.id.clone());
    let works_on = |task: &NodeId| {
        let run = Run {
            delegated_task_id: Some(Some(task.clone())),
            ..run.clone()
        };
        child_scope.draft(EventBody::RunUpdated(Box::new(run)))
    };
    let open = task_of_child(latest.as_ref())
        .filter(|task| value(&task.cancelled_run_id).is_none() && task.result.is_none());
    if let Some(open) = open {
        cx.emit(works_on(&open.id));
        return Ok(());
    }
    let Some(owner) = rules::follow_up_owner_run(&parent.runs) else {
        return Ok(());
    };
    let Some(root) = owner.root_node_id.clone() else {
        return Ok(());
    };
    let provider = run_provider_records(cx.reads, parent_id, &owner.id, &root).await?;
    let agent = &run.provider_instance_id;
    let agent = adapter(services.adapters.get(), command, agent).await?;

    let (status, node_status, item_status) = match run.status {
        RunStatus::Queued if value(&run.queue_held) == Some(&true) => {
            (TaskStatus::Idle, NodeStatus::Idle, ItemStatus::Idle)
        }
        RunStatus::Queued => (
            TaskStatus::Pending,
            NodeStatus::Pending,
            ItemStatus::Pending,
        ),
        _ => (
            TaskStatus::Running,
            NodeStatus::Running,
            ItemStatus::Running,
        ),
    };
    let task = Subagent {
        created_by: sent.created_by,
        driver: agent.driver().clone(),
        id: derive::delegated_task_node(&sent.command_id),
        run_id: Some(owner.id.clone()),
        parent_node_id: root.clone(),
        provider_instance_id: run.provider_instance_id.clone(),
        provider_thread_id: run.provider_thread_id.clone(),
        model: Some(run.model_selection.model.to_string()),
        model_selection: Some(Some(run.model_selection.clone())),
        prompt: sent.text.clone(),
        title: Some(child.title.to_string()),
        completion_wake: Some(Some(Wake::Always)),
        completion_delivery: in_state(DeliveryState::Pending),
        status,
        progress: None,
        cancelled_run_id: None,
        result: None,
        started_at: Some(now),
        completed_at: None,
        updated_at: now,
        ..original.clone()
    };
    let node = task_node(&task, &root, node_status, now);
    let item = SubagentItem {
        provider_thread_id: owner.provider_thread_id.clone(),
        provider_turn_id: current_turn(&provider, owner),
        ordinal: next_ordinal(cx, parent_id).await?,
        ..task_item(&sent.command_id, &task, item_status, now)
    };

    reopen_after_stop(cx, owner, now).await?;
    cx.emit(works_on(&task.id));
    let mut scope = Scope::new(parent_id, now);
    scope.run_id = task.run_id.clone();
    scope.node_id = Some(task.id.clone());
    cx.emit(scope.draft(EventBody::NodeUpdated(Box::new(node))));
    cx.emit(scope.draft(EventBody::SubagentUpdated(Box::new(task))));
    let item = EventBody::TurnItemUpdated(Box::new(TurnItem::Subagent(Box::new(item))));
    cx.emit(scope.draft(item));
    Ok(())
}

/// The run this message gave a new attempt, and when it was sent. A message
/// that joins a running attempt changes nothing: what that one settles was
/// fixed when it began.
async fn started_run(
    cx: &Decide<'_>,
    sent: &MessageCommand,
) -> Result<Option<(Run, Timestamp)>, DispatchError> {
    let events = &cx.plan.events;
    let message = { events.iter().rev() }.find_map(|event| match &event.body {
        EventBody::MessageUpdated(message) if message.id == sent.message_id => Some(message),
        _ => None,
    });
    let Some((message, run_id)) = message.and_then(|it| Some((it, it.run_id.as_ref()?))) else {
        return Ok(None);
    };
    let starts = events.iter().any(|event| match &event.body {
        EventBody::RunCreated(run) => run.id == *run_id,
        EventBody::RunAttemptCreated(attempt) => attempt.run_id == *run_id,
        _ => false,
    });
    if !starts {
        return Ok(None);
    }
    let filter = RecordFilter {
        run_ids: Some(vec![run_id.clone()]),
        ..Default::default()
    };
    let fields = [RecordField::Runs];
    let stored = cx.records_with_pending(&sent.thread_id, &fields, filter);
    let run = { stored.await? }
        .runs
        .into_iter()
        .find(|run| run.id == *run_id);
    Ok(run.map(|run| (run, message.created_at)))
}

/// What a wake of the child belongs to: the follow-up whose run began the work
/// that woke it, or the latest.
async fn continued_task(cx: &Decide<'_>, run: &Run) -> Result<Option<NodeId>, DispatchError> {
    let fields = [RecordField::Runs, RecordField::ProviderThreads];
    let stored = cx.records(&run.thread_id, &fields, RecordFilter::default());
    let stored = stored.await?;
    let work: HashSet<&RunId> = { stored.provider_threads.iter() }
        .flat_map(pending_tasks)
        .filter(|task| rules::background_work_holds_completion(std::slice::from_ref(*task)))
        .filter_map(crate::progress::background_task_run)
        .collect();
    let mut followups: Vec<&Run> = { stored.runs.iter() }
        .filter(|it| it.id != run.id && value(&it.delegated_task_id).is_some())
        .collect();
    followups.sort_by_key(|run| std::cmp::Reverse(run.ordinal));
    let of_work = followups.iter().find(|run| work.contains(&run.id));
    let found = of_work.or(followups.first());
    Ok(found.and_then(|run| value(&run.delegated_task_id).cloned()))
}

/// Stop dropped the results that were owed then. The answer to a message sent
/// after it is owed again.
async fn reopen_after_stop(
    cx: &mut Decide<'_>,
    owner: &Run,
    now: Timestamp,
) -> Result<(), DispatchError> {
    let Some(stopped) = cohort(owner).filter(|it| it.disposition == Disposition::Stopped) else {
        return Ok(());
    };
    let updated = Run {
        delegated_completion: Some(Some(Cohort {
            disposition: Disposition::Open,
            reopened_after_stop: Some(lit::True),
            ..stopped.clone()
        })),
        ..owner.clone()
    };
    let scope = Scope::of_run(&updated, now);
    cx.emit(scope.draft(EventBody::RunUpdated(Box::new(updated))));
    Ok(())
}
