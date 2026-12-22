//! `delegated_task.request`: the task in the parent, the child thread, and the
//! child's first message (`Orchestrator.ts:11575-11856`).

use talia_contracts::{
    OrchestrationV2AppThreadForkedFrom as ForkedFrom,
    OrchestrationV2AppThreadForkedFromNode as ForkedFromNode,
    OrchestrationV2AppThreadLineage as Lineage,
    OrchestrationV2AppThreadLineageRelationshipToParent as Relationship,
    OrchestrationV2CommandDelegatedTaskRequest as Request,
    OrchestrationV2CommandDelegatedTaskRequestCompletionWake as RequestedWake,
    OrchestrationV2CommandMessageDispatch as MessageCommand,
    OrchestrationV2CommandMessageDispatchDispatchMode as DispatchMode,
    OrchestrationV2CommandMessageDispatchDispatchModeDeferStart as DeferStart,
    OrchestrationV2CommandMessageDispatchDispatchModeStartImmediately as StartImmediately,
    OrchestrationV2ContextTransferType as TransferType,
    OrchestrationV2ExecutionNodeStatus as NodeStatus,
    OrchestrationV2SubagentCompletionWake as Wake, OrchestrationV2SubagentOrigin as Origin,
    OrchestrationV2SubagentStatus as TaskStatus, OrchestrationV2TurnItemStatus as ItemStatus,
    OrchestrationV2TurnItemSubagent as SubagentItem, TrimmedNonEmptyString,
};
use talia_kernel::{Decide, DispatchError, RecordFilter, cause};
use talia_model::*;
use talia_rules::{self as rules, TurnItemFields};

use crate::Services;
use crate::records::{PlainMessage, Transfer, plain_message, task_item, task_node, transfer};
use crate::support::{
    Scope, adapter, current_turn, projection, read, run_provider_records, stop_reached, value,
};

pub(crate) async fn request(
    services: &Services,
    cx: &mut Decide<'_>,
    command: &Command,
    sent: &Request,
) -> Result<(), DispatchError> {
    let (parent, parent_run, root_node_id) = parent_of(cx, command, sent).await?;
    let instance = &sent.model_selection.instance_id;
    let target = adapter(services.adapters.get(), command, instance).await?;
    let driver = target.driver().clone();

    let now = value(&sent.created_at).copied().unwrap_or_else(|| cx.now());
    let node_id = derive::delegated_task_node(&sent.command_id);
    let child_id = derive::delegated_task_thread(&sent.command_id);
    let title = value(&sent.title);
    // Upstream numbers an untitled task by the parent's tasks. A task is never
    // blank, so its text always makes the title.
    let child_title = rules::subagent_thread_title(
        &parent.thread.title,
        title.map(|title| title.as_str()),
        &sent.task,
        1,
    );
    let child_title: TrimmedNonEmptyString = child_title
        .try_into()
        .map_err(|error: talia_contracts::BlankStringError| cx.fail(command, cause(error)))?;

    let mut child = child_thread(ChildThread {
        parent: &parent.thread,
        id: child_id.clone(),
        node_id: node_id.clone(),
        model_selection: sent.model_selection.clone(),
        title: child_title.clone(),
        now,
    });
    child.created_by = sent.created_by;
    child.creation_source = sent.creation_source;
    child.runtime_mode = sent.runtime_mode;
    child.interaction_mode = sent.interaction_mode;
    let workspace = value(&sent.workspace_strategy);
    if workspace.is_some() {
        child.branch = None;
        child.worktree_path = None;
    }

    let task = Subagent {
        id: node_id.clone(),
        thread_id: sent.parent_thread_id.clone(),
        run_id: Some(parent_run.id.clone()),
        parent_node_id: sent.parent_node_id.clone(),
        origin: Origin::AppOwned,
        created_by: sent.created_by,
        driver: driver.clone(),
        provider_instance_id: instance.clone(),
        provider_thread_id: None,
        child_thread_id: Some(child_id.clone()),
        remote_child: None,
        remote_result_run_id: None,
        native_task_ref: None,
        prompt: sent.task.to_string(),
        title: title.map(ToString::to_string),
        model: Some(sent.model_selection.model.to_string()),
        model_selection: Some(Some(sent.model_selection.clone())),
        executed_model: None,
        completion_wake: value(&sent.completion_wake).map(|wake| {
            Some(match wake {
                RequestedWake::Always => Wake::Always,
                RequestedWake::SettledOnly => Wake::SettledOnly,
            })
        }),
        completion_delivery: None,
        cancelled_run_id: None,
        status: TaskStatus::Running,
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
    let node = task_node(&task, &root_node_id, NodeStatus::Running, now);
    let item = SubagentItem {
        provider_thread_id: parent_run.provider_thread_id.clone(),
        provider_turn_id: current_turn(&parent, &parent_run),
        ordinal: next_ordinal(cx, &sent.parent_thread_id).await?,
        title: Some(title.unwrap_or(&child_title).to_string()),
        ..task_item(&sent.command_id, &task, ItemStatus::Running, now)
    };

    let mut scope = Scope::new(&child_id, now);
    scope.driver = Some(driver);
    scope.instance = Some(instance.clone());
    cx.emit(scope.draft(EventBody::ThreadCreated(Box::new(child))));
    let scope = Scope::of_task(&task, now);
    cx.emit(scope.draft(EventBody::NodeUpdated(Box::new(node))));
    cx.emit(scope.draft(EventBody::SubagentUpdated(Box::new(task))));
    let item = EventBody::TurnItemUpdated(Box::new(TurnItem::Subagent(Box::new(item))));
    cx.emit(scope.draft(item));

    let first = Command::from(ClientCommand::MessageDispatch(Box::new(first_message(
        sent,
    ))));
    cx.nested(&first).await?;
    let fields = [RecordField::Runs];
    let child = { cx.records_with_pending(&child_id, &fields, RecordFilter::default()) }.await?;
    let Some(child_run) = child.runs.first() else {
        let why = format!("Delegated child thread {child_id} did not create a run.");
        return Err(cx.fail(command, cause(why)));
    };
    emit_spawn_transfer(cx, sent, &parent, &parent_run, child_run, now);
    Ok(())
}

/// The run that delegates, still at work, with the node that asked.
async fn parent_of(
    cx: &Decide<'_>,
    command: &Command,
    sent: &Request,
) -> Result<(ThreadRecords, Run, NodeId), DispatchError> {
    let (thread_id, run_id) = (&sent.parent_thread_id, &sent.parent_run_id);
    let parent = run_provider_records(cx.reads, thread_id, run_id, &sent.parent_node_id).await?;
    let refuse = |why: String| cx.fail(command, cause(why));
    let run = parent.runs.iter().find(|run| run.id == *run_id).cloned();
    let active = match &run {
        None => false,
        Some(run) => rules::is_active_run(run) || background_subagent_outlives(cx, run).await?,
    };
    let Some(run) = run.filter(|_| active) else {
        return Err(refuse(format!("Parent run {run_id} is not active.")));
    };
    let stopping = stop_reached(cx.reads, thread_id, run_id).await;
    if stopping.map_err(|error| cx.fail(command, inner_cause(error)))? {
        return Err(refuse(format!("Parent run {run_id} is stopping.")));
    }
    let is_of_run = parent
        .nodes
        .iter()
        .any(|node| node.id == sent.parent_node_id && node.run_id.as_ref() == Some(&run.id));
    match run.root_node_id.clone().filter(|_| is_of_run) {
        Some(root) => Ok((parent, run, root)),
        None => Err(refuse(format!(
            "Parent node {} is not part of active run {}.",
            sent.parent_node_id, run.id
        ))),
    }
}

/// The error a read failed with, without the projection error around it.
fn inner_cause(error: DispatchError) -> talia_kernel::Cause {
    match error {
        DispatchError::Projection {
            cause: Some(cause), ..
        } => cause,
        error => cause(error),
    }
}

/// A native background subagent keeps working, and delegating, after the latest
/// run settles (`backgroundSubagentOutlivesRun`).
async fn background_subagent_outlives(cx: &Decide<'_>, run: &Run) -> Result<bool, DispatchError> {
    let fields = [
        RecordField::Runs,
        RecordField::ProviderThreads,
        RecordField::TurnItems,
    ];
    let filter = RecordFilter {
        turn_item_types: Some(vec!["subagent"]),
        ..Default::default()
    };
    let records = read(cx.reads, &run.thread_id, &fields, filter).await?;
    let latest = rules::latest_started_run(&records.runs);
    if records.thread.archived_at.is_some()
        || records.thread.deleted_at.is_some()
        || records.runs.iter().any(rules::is_active_run)
        || latest.map(|latest| &latest.id) != Some(&run.id)
    {
        return Ok(false);
    }
    let owners = records.turn_items.iter().filter_map(|item| {
        let owner = item.provider_thread_id()?;
        let owner = { records.provider_threads.iter() }.find(|thread| thread.id == *owner)?;
        Some((item.id().clone(), owner.provider_instance_id.clone()))
    });
    let owners = owners.collect();
    let pending = rules::pending_background_work(&rules::BackgroundWork {
        latest_run: latest,
        provider_threads: &records.provider_threads,
        turn_items: &records.turn_items,
        active_provider_thread_id: records.thread.active_provider_thread_id.as_ref(),
        has_active_run: None,
        runs: Some(&records.runs),
        pull_requests: &[],
        owning_instances: Some(&owners),
    });
    Ok(rules::has_pending_background_subagent(
        &pending,
        Some(run.provider_instance_id.as_str()),
    ))
}

pub(crate) async fn next_ordinal(
    cx: &Decide<'_>,
    thread_id: &ThreadId,
) -> Result<u64, DispatchError> {
    let next = cx.reads.next_turn_item_ordinal(thread_id).await;
    next.map_err(|error| projection(thread_id, error))
}

struct ChildThread<'a> {
    parent: &'a Thread,
    id: ThreadId,
    node_id: NodeId,
    model_selection: ModelSelection,
    title: TrimmedNonEmptyString,
    now: Timestamp,
}

/// The parent's thread as its child starts out (`makeSubagentChildThread`,
/// `subagentProjection.ts:55`): folder, project and modes stay, everything that
/// happened to the parent does not.
fn child_thread(input: ChildThread<'_>) -> Thread {
    let parent = input.parent;
    Thread {
        id: input.id,
        title: input.title,
        title_regeneration: Some(None),
        title_renamed: Some(Some(false)),
        linked_pull_request: Some(None),
        pull_requests: Some(Some(Vec::new())),
        issues: Some(Some(Vec::new())),
        history_origin: None,
        // The one who delegated the parent did not delegate the child, and the
        // child joins neither the parent's move nor its group.
        delegated_from: None,
        handoff: None,
        group: None,
        provider_instance_id: input.model_selection.instance_id.clone(),
        model_selection: input.model_selection,
        active_provider_thread_id: None,
        lineage: Lineage {
            parent_thread_id: Some(parent.id.clone()),
            relationship_to_parent: Some(Relationship::Subagent),
            root_thread_id: parent.lineage.root_thread_id.clone(),
            side_chat: None,
            side_chat_context_thread_id: None,
            workflow_step: None,
        },
        forked_from: Some(ForkedFrom::Node(ForkedFromNode {
            r#type: Default::default(),
            node_id: input.node_id,
        })),
        created_at: input.now,
        updated_at: input.now,
        archived_at: None,
        settled_override: None,
        settled_at: None,
        snoozed_until: Some(None),
        snoozed_at: Some(None),
        pinned_at: Some(None),
        pin_order_key: Some(None),
        auto_settle_disabled_at: Some(None),
        // A guest link belongs to the thread it was made for.
        guest_share: Some(None),
        last_visited_at: None,
        deleted_at: None,
        ..parent.clone()
    }
}

/// The task as the child's first message, sent by the parent.
fn first_message(sent: &Request) -> MessageCommand {
    let dispatch_mode = match value(&sent.workspace_strategy) {
        None => DispatchMode::StartImmediately(StartImmediately {
            r#type: Default::default(),
        }),
        Some(strategy) => DispatchMode::DeferStart(DeferStart {
            r#type: Default::default(),
            workspace_strategy: Some(Some(strategy.clone())),
        }),
    };
    MessageCommand {
        created_by: sent.created_by,
        creation_source: sent.creation_source,
        sender_thread_id: Some(Some(sent.parent_thread_id.clone())),
        model_selection: Some(Some(sent.model_selection.clone())),
        ..plain_message(PlainMessage {
            command_id: sent.command_id.clone(),
            thread_id: derive::delegated_task_thread(&sent.command_id),
            message_id: derive::delegated_task_message(&sent.command_id),
            text: sent.task.to_string(),
            dispatch_mode,
        })
    }
}

/// Where the child's context comes from: the task's card in the parent.
fn emit_spawn_transfer(
    cx: &mut Decide<'_>,
    sent: &Request,
    parent: &ThreadRecords,
    parent_run: &Run,
    child_run: &Run,
    now: Timestamp,
) {
    let mut source_point = rules::context_source_point_for_run(parent, parent_run);
    source_point.turn_item_id = Some(Some(derive::delegated_task_turn_item(&sent.command_id)));
    let instance = &sent.model_selection.instance_id;
    let input = Transfer {
        kind: TransferType::SubagentSpawn,
        source_point,
        source_instance: parent_run.provider_instance_id.clone(),
        target_thread_id: child_run.thread_id.clone(),
        target_instance: instance.clone(),
        target_run_id: Some(child_run.id.clone()),
        created_by: sent.created_by,
    };
    let transfer = transfer(cx.env, input, now);
    let mut scope = Scope::new(&child_run.thread_id, now);
    scope.run_id = Some(child_run.id.clone());
    scope.instance = Some(instance.clone());
    cx.emit(scope.draft(EventBody::ContextTransferCreated(Box::new(transfer))));
}
