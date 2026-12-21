//! Archiving: the work it ends and the side chats it takes along
//! (`Orchestrator.ts:6789-6975` and `18872-18905`).

use talia_contracts::{
    CommandId, OrchestrationV2ContextTransferType as TransferType,
    OrchestrationV2DelegatedCompletionCohort as Cohort,
    OrchestrationV2DelegatedCompletionCohortDisposition as Disposition,
    OrchestrationV2DelegatedCompletionTaskDelivery as TaskDelivery,
    OrchestrationV2DelegatedCompletionTaskDeliveryState as DeliveryState,
    OrchestrationV2ExecutionNodeStatus as NodeStatus,
    OrchestrationV2LinkRequestStatus as LinkStatus,
    OrchestrationV2RunAttemptStatus as AttemptStatus,
    OrchestrationV2RuntimeRequestResponseCapability as ResponseCapability,
    OrchestrationV2RuntimeRequestResponseCapabilityNotResumable as NotResumable,
    OrchestrationV2RuntimeRequestStatus as RequestStatus, OrchestrationV2SubagentOrigin as Origin,
    OrchestrationV2TurnItemStatus as ItemStatus, PositiveInt,
};
use talia_kernel::{Decide, DispatchError, RecordFilter};
use talia_model::{
    ClientCommand, Command, EventBody, EventDraft, RecordField, Run, RunAttempt, RunStatus,
    Subagent, ThreadId, ThreadRecords, Timestamp, TurnItem,
};
use talia_rules::{WorkStatus, latest_started_run};

use crate::Services;
use crate::helpers::{find_thread, value};
use crate::mutation::{self, Origin as Asker};

const WORKSPACE_PREPARATION_INPUT: &str = "Preparing workspace";

/// What archiving looks at: the live work of the thread.
pub(crate) async fn load(
    cx: &Decide<'_>,
    thread_id: &ThreadId,
) -> Result<ThreadRecords, DispatchError> {
    let mut records = cx
        .records(
            thread_id,
            &[
                RecordField::Runs,
                RecordField::Attempts,
                RecordField::Nodes,
                RecordField::RuntimeRequests,
                RecordField::Subagents,
                RecordField::TurnItems,
            ],
            RecordFilter {
                turn_item_types: Some(vec![
                    "command_execution",
                    "approval_request",
                    "user_input_request",
                ]),
                turn_item_statuses: Some(vec!["pending", "running", "waiting"]),
                ..RecordFilter::default()
            },
        )
        .await?;
    records
        .runtime_requests
        .retain(|request| request.status == RequestStatus::Pending);
    let runs = &records.runs;
    records
        .subagents
        .retain(|task| task.origin == Origin::AppOwned && !is_settled(task, runs));
    Ok(records)
}

/// An ended task whose result has been taken, and whose run is over.
fn is_settled(task: &Subagent, runs: &[Run]) -> bool {
    !task.status.is_work_active()
        && task.status.as_str() != "idle"
        && is_delivery_closed(task)
        && !runs.iter().any(|run| {
            Some(&run.id) == task.run_id.as_ref()
                && matches!(
                    run.status,
                    RunStatus::Preparing
                        | RunStatus::Queued
                        | RunStatus::Starting
                        | RunStatus::Running
                        | RunStatus::Waiting
                )
        })
}

fn is_delivery_closed(task: &Subagent) -> bool {
    value(&task.completion_delivery).is_some_and(|delivery| {
        matches!(
            delivery.state,
            DeliveryState::Acknowledged | DeliveryState::Delivered | DeliveryState::Disposed
        )
    })
}

fn event(thread_id: &ThreadId, at: Timestamp, body: EventBody) -> EventDraft {
    EventDraft::new(thread_id.clone(), at, body)
}

/// Cancels queued and preparing runs, pending requests and the delegated
/// results the thread still waits for.
pub(crate) async fn end_work(
    cx: &mut Decide<'_>,
    thread_id: &ThreadId,
    records: ThreadRecords,
    now: Timestamp,
) -> Result<(), DispatchError> {
    let to_cancel: Vec<&Run> = records
        .runs
        .iter()
        .filter(|run| matches!(run.status, RunStatus::Queued | RunStatus::Preparing))
        .collect();
    let cancelled: Vec<Run> = to_cancel
        .iter()
        .map(|run| Run {
            status: RunStatus::Cancelled,
            queue_position: Some(None),
            completed_at: Some(now),
            ..(*run).clone()
        })
        .collect();
    for run in &cancelled {
        cx.emit(
            event(thread_id, now, EventBody::RunUpdated(Box::new(run.clone())))
                .run(run.id.clone())
                .instance(run.provider_instance_id.clone()),
        );
    }
    for run in &to_cancel {
        if run.status != RunStatus::Preparing {
            continue;
        }
        let preparation = records.turn_items.iter().find_map(|item| match item {
            TurnItem::CommandExecution(item)
                if item.run_id.as_ref() == Some(&run.id)
                    && item.input == WORKSPACE_PREPARATION_INPUT
                    && item.status == ItemStatus::Running =>
            {
                Some(item.clone())
            }
            _ => None,
        });
        let Some(mut item) = preparation else {
            continue;
        };
        item.status = ItemStatus::Cancelled;
        item.title = Some("Workspace preparation cancelled".to_owned());
        item.completed_at = Some(now);
        item.updated_at = now;
        let node = item.node_id.clone();
        let mut draft = event(
            thread_id,
            now,
            EventBody::TurnItemUpdated(Box::new(TurnItem::CommandExecution(item))),
        )
        .run(run.id.clone())
        .instance(run.provider_instance_id.clone());
        draft.node_id = node;
        cx.emit(draft);
    }
    let cancelled_run =
        |id: Option<&talia_model::RunId>| cancelled.iter().find(|run| Some(&run.id) == id);
    for attempt in &records.attempts {
        let Some(run) = cancelled_run(Some(&attempt.run_id)) else {
            continue;
        };
        if !matches!(
            attempt.status,
            AttemptStatus::Pending | AttemptStatus::Running
        ) {
            continue;
        }
        let attempt = RunAttempt {
            status: AttemptStatus::Cancelled,
            completed_at: Some(now),
            ..attempt.clone()
        };
        cx.emit(
            event(
                thread_id,
                now,
                EventBody::RunAttemptUpdated(Box::new(attempt.clone())),
            )
            .run(attempt.run_id.clone())
            .node(attempt.root_node_id.clone())
            .instance(run.provider_instance_id.clone()),
        );
    }
    for node in &records.nodes {
        let Some(run) = cancelled_run(node.run_id.as_ref()) else {
            continue;
        };
        if !node.status.is_work_active() {
            continue;
        }
        let mut node = node.clone();
        node.status = NodeStatus::Cancelled;
        node.completed_at = Some(now);
        cx.emit(
            event(
                thread_id,
                now,
                EventBody::NodeUpdated(Box::new(node.clone())),
            )
            .run(run.id.clone())
            .node(node.id.clone())
            .instance(run.provider_instance_id.clone()),
        );
    }

    if !records.runtime_requests.is_empty() {
        for request in &records.runtime_requests {
            let mut request = request.clone();
            request.status = RequestStatus::Cancelled;
            request.response_capability = ResponseCapability::NotResumable(NotResumable {
                r#type: Default::default(),
                reason: "The thread was archived.".to_owned(),
            });
            request.resolved_at = Some(now);
            let node = request.node_id.clone();
            cx.emit(
                event(
                    thread_id,
                    now,
                    EventBody::RuntimeRequestUpdated(Box::new(request)),
                )
                .node(node),
            );
        }
        let waited_on = records.nodes.iter().filter(|node| {
            records
                .runtime_requests
                .iter()
                .any(|request| request.node_id == node.id)
                && cancelled_run(node.run_id.as_ref()).is_none()
                && node.status.is_work_active()
        });
        for node in waited_on {
            let mut node = node.clone();
            node.status = NodeStatus::Cancelled;
            node.completed_at = Some(now);
            let run = node.run_id.clone();
            let id = node.id.clone();
            let mut draft = event(thread_id, now, EventBody::NodeUpdated(Box::new(node))).node(id);
            draft.run_id = run;
            cx.emit(draft);
        }
        for item in &records.turn_items {
            let pending = |id: &talia_model::RuntimeRequestId| {
                records
                    .runtime_requests
                    .iter()
                    .any(|request| request.id == *id)
            };
            let open = |status: ItemStatus| {
                matches!(
                    status,
                    ItemStatus::Pending | ItemStatus::Running | ItemStatus::Waiting
                )
            };
            let (item, run, node) = match item {
                TurnItem::ApprovalRequest(item)
                    if pending(&item.request_id) && open(item.status) =>
                {
                    let mut item = item.clone();
                    item.status = ItemStatus::Cancelled;
                    item.completed_at = Some(now);
                    item.updated_at = now;
                    let (run, node) = (item.run_id.clone(), item.node_id.clone());
                    (TurnItem::ApprovalRequest(item), run, node)
                }
                TurnItem::UserInputRequest(item)
                    if pending(&item.request_id) && open(item.status) =>
                {
                    let mut item = item.clone();
                    item.status = ItemStatus::Cancelled;
                    item.completed_at = Some(now);
                    item.updated_at = now;
                    let (run, node) = (item.run_id.clone(), item.node_id.clone());
                    (TurnItem::UserInputRequest(item), run, node)
                }
                _ => continue,
            };
            let mut draft = event(thread_id, now, EventBody::TurnItemUpdated(Box::new(item)));
            draft.run_id = run;
            draft.node_id = node;
            cx.emit(draft);
        }
    }

    // Disposal writes whole runs: it starts from the cancellations, and keeps
    // a run whose checkpoint is still being taken as waiting.
    let mut runs = records.runs.clone();
    if let Some(latest) = latest_started_run(&records.runs)
        && latest.status == RunStatus::Completed
        && latest.checkpoint_id.is_none()
    {
        let unsettled = cx.reads.has_unsettled_capture(thread_id).await;
        if unsettled.unwrap_or(false) {
            for run in &mut runs {
                if run.id == latest.id {
                    run.status = RunStatus::Waiting;
                    run.completed_at = None;
                }
            }
        }
    }
    for run in &mut runs {
        if let Some(replaced) = cancelled_run(Some(&run.id)) {
            *run = replaced.clone();
        }
    }
    let disposal = dispose_cohorts(&runs, &records.subagents, now);
    for draft in disposal {
        cx.emit(draft);
    }
    Ok(())
}

/// Ends every cohort of delegated results without delivering them
/// (`disposeAllDelegatedCompletionCohorts`).
pub(crate) fn dispose_cohorts(
    runs: &[Run],
    subagents: &[Subagent],
    now: Timestamp,
) -> Vec<EventDraft> {
    let mut parents: Vec<&talia_model::RunId> = Vec::new();
    let with_cohort = runs
        .iter()
        .filter(|run| run.delegated_completion.is_some())
        .map(|run| &run.id);
    let with_tasks = subagents
        .iter()
        .filter(|task| task.origin == Origin::AppOwned)
        .filter_map(|task| task.run_id.as_ref());
    for id in with_cohort.chain(with_tasks) {
        if !parents.contains(&id) {
            parents.push(id);
        }
    }

    let mut drafts = Vec::new();
    for parent in parents {
        let Some(run) = runs.iter().find(|run| run.id == *parent) else {
            continue;
        };
        let cohort = value(&run.delegated_completion);
        let mut updated = run.clone();
        updated.delegated_completion = Some(Some(Cohort {
            disposition: Disposition::Disposed,
            reopened_after_stop: None,
            next_generation: cohort.map_or_else(first_generation, |cohort| cohort.next_generation),
            delivery: None,
        }));
        let mut draft = event(
            &run.thread_id,
            now,
            EventBody::RunUpdated(Box::new(updated)),
        )
        .run(run.id.clone())
        .instance(run.provider_instance_id.clone());
        draft.node_id = run.root_node_id.clone();
        drafts.push(draft);

        let tasks = subagents
            .iter()
            .filter(|task| task.origin == Origin::AppOwned && task.run_id.as_ref() == Some(parent));
        for task in tasks {
            if is_delivery_closed(task) {
                continue;
            }
            let mut updated = task.clone();
            updated.completion_delivery = Some(Some(TaskDelivery {
                state: DeliveryState::Disposed,
                observed_by_run_id: None,
                shared_remote_result: None,
            }));
            updated.updated_at = now;
            let mut draft = event(
                &run.thread_id,
                now,
                EventBody::SubagentUpdated(Box::new(updated)),
            )
            .run(run.id.clone())
            .node(task.id.clone())
            .instance(task.provider_instance_id.clone());
            draft.driver = Some(task.driver.clone());
            drafts.push(draft);
        }
    }
    drafts
}

fn first_generation() -> PositiveInt {
    PositiveInt::from(1_u8)
}

/// Link requests still waiting for a person are withdrawn.
pub(crate) async fn close_link_requests(
    cx: &mut Decide<'_>,
    thread_id: &ThreadId,
    now: Timestamp,
) -> Result<(), DispatchError> {
    let records = cx
        .records(
            thread_id,
            &[RecordField::TurnItems],
            RecordFilter {
                turn_item_types: Some(vec!["link_request"]),
                turn_item_statuses: Some(vec!["waiting"]),
                ..RecordFilter::default()
            },
        )
        .await?;
    for item in records.turn_items {
        let TurnItem::LinkRequest(mut item) = item else {
            continue;
        };
        if item.status != ItemStatus::Waiting || item.link_status != LinkStatus::Pending {
            continue;
        }
        item.status = ItemStatus::Cancelled;
        item.link_status = LinkStatus::Cancelled;
        item.completed_at = Some(now);
        item.updated_at = now;
        let (run, node) = (item.run_id.clone(), item.node_id.clone());
        let mut draft = event(
            thread_id,
            now,
            EventBody::TurnItemUpdated(Box::new(TurnItem::LinkRequest(item))),
        );
        draft.run_id = run;
        draft.node_id = node;
        cx.emit(draft);
    }
    Ok(())
}

/// The side chats forked from a thread that are not deleted.
pub(crate) async fn side_chats(
    cx: &Decide<'_>,
    thread_id: &ThreadId,
) -> Result<Vec<ThreadId>, DispatchError> {
    let records = cx
        .records(
            thread_id,
            &[RecordField::ContextTransfers],
            RecordFilter::default(),
        )
        .await;
    let records = match records {
        Ok(records) => records,
        // A thread that is not stored has none; the command itself reports it.
        Err(_) if find_thread(cx, thread_id).await?.is_none() => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let mut children = Vec::new();
    for transfer in &records.context_transfers {
        if transfer.r#type != TransferType::Fork || transfer.source_thread_id != *thread_id {
            continue;
        }
        let child = find_thread(cx, &transfer.target_thread_id).await?;
        if let Some(child) = child
            && value(&child.lineage.side_chat) == Some(&true)
            && child.deleted_at.is_none()
            && !children.contains(&child.id)
        {
            children.push(child.id);
        }
    }
    Ok(children)
}

/// `thread.archive` and `thread.unarchive`, and the same for the side chats
/// that follow their parent.
pub(crate) async fn with_side_chats(
    services: &Services,
    cx: &mut Decide<'_>,
    command: &Command,
    client: &ClientCommand,
) -> Result<(), DispatchError> {
    let thread_id = command.thread_id().clone();
    let children = side_chats(cx, &thread_id).await?;
    let parent_archived_at = find_thread(cx, &thread_id)
        .await?
        .and_then(|thread| thread.archived_at);
    mutation::mutate(services, cx, command, client, Asker::Client).await?;
    for child in children {
        let archived_at = find_thread(cx, &child)
            .await?
            .and_then(|thread| thread.archived_at);
        let follows = match client {
            ClientCommand::ThreadArchive(_) => archived_at.is_none(),
            // Only the ones this parent's archive took.
            _ => archived_at
                .zip(parent_archived_at)
                .is_some_and(|(child, parent)| child >= parent),
        };
        if !follows {
            continue;
        }
        let Ok(command_id) = CommandId::new(format!("{}:side-chat:{child}", command.command_id()))
        else {
            continue;
        };
        let mut client = client.clone();
        match &mut client {
            ClientCommand::ThreadArchive(archive) => {
                archive.command_id = command_id;
                archive.thread_id = child;
            }
            ClientCommand::ThreadUnarchive(unarchive) => {
                unarchive.command_id = command_id;
                unarchive.thread_id = child;
            }
            _ => continue,
        }
        let command = Command::from(client.clone());
        mutation::mutate(services, cx, &command, &client, Asker::SideChat).await?;
    }
    Ok(())
}
