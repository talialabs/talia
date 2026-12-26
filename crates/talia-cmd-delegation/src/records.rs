//! Records that more than one step writes: a task's node and card, a message the
//! server sends, a context transfer.

use talia_contracts::{
    OrchestrationV2Actor as Actor, OrchestrationV2CommandMessageDispatch as MessageCommand,
    OrchestrationV2CommandMessageDispatchDispatchMode as DispatchMode,
    OrchestrationV2ContextSourcePoint as SourcePoint,
    OrchestrationV2ContextTransferStatus as TransferStatus,
    OrchestrationV2ContextTransferType as TransferType,
    OrchestrationV2ExecutionNodeKind as NodeKind, OrchestrationV2ExecutionNodeStatus as NodeStatus,
    OrchestrationV2TurnItemStatus as ItemStatus, OrchestrationV2TurnItemSubagent as SubagentItem,
    OrchestrationV2TurnItemSubagentOrigin as ItemOrigin,
};
use talia_kernel::Env;
use talia_model::*;

/// The node of a task, which shares its id.
pub(crate) fn task_node(
    task: &Subagent,
    root_node_id: &NodeId,
    status: NodeStatus,
    now: Timestamp,
) -> Node {
    Node {
        id: task.id.clone(),
        thread_id: task.thread_id.clone(),
        run_id: task.run_id.clone(),
        parent_node_id: Some(task.parent_node_id.clone()),
        root_node_id: root_node_id.clone(),
        kind: NodeKind::Subagent,
        status,
        counts_for_run: false,
        provider_thread_id: task.provider_thread_id.clone(),
        provider_turn_id: None,
        native_item_ref: None,
        runtime_request_id: None,
        checkpoint_scope_id: None,
        started_at: Some(now),
        completed_at: None,
    }
}

/// The card of a new task in the parent's timeline. Its place and turn are the
/// caller's to fill.
pub(crate) fn task_item(
    command_id: &CommandId,
    task: &Subagent,
    status: ItemStatus,
    now: Timestamp,
) -> SubagentItem {
    SubagentItem {
        deferred_work: None,
        tool_non_execution_kind: None,
        tool_surface: None,
        tool_icon: None,
        tool_source: None,
        id: derive::delegated_task_turn_item(command_id),
        thread_id: task.thread_id.clone(),
        run_id: task.run_id.clone(),
        node_id: Some(task.id.clone()),
        provider_thread_id: None,
        provider_turn_id: None,
        native_item_ref: None,
        parent_item_id: None,
        ordinal: 0,
        status,
        title: task.title.clone(),
        started_at: Some(now),
        completed_at: None,
        updated_at: now,
        r#type: Default::default(),
        subagent_id: task.id.clone(),
        origin: ItemOrigin::AppOwned,
        driver: task.driver.clone(),
        provider_instance_id: task.provider_instance_id.clone(),
        child_thread_id: task.child_thread_id.clone(),
        remote_child: None,
        prompt: task.prompt.clone(),
        progress: None,
        result: None,
        prompt_omitted: None,
        result_omitted: None,
    }
}

pub(crate) struct PlainMessage {
    pub command_id: CommandId,
    pub thread_id: ThreadId,
    pub message_id: MessageId,
    pub text: String,
    pub dispatch_mode: DispatchMode,
}

/// A message an agent sends through the server, with nothing optional set.
pub(crate) fn plain_message(message: PlainMessage) -> MessageCommand {
    MessageCommand {
        r#type: Default::default(),
        notification: None,
        guest_message_id: None,
        created_by: talia_contracts::OrchestrationV2Actor::Agent,
        creation_source: talia_contracts::OrchestrationV2CreationSource::Server,
        scheduled_task_id: None,
        sender_thread_id: None,
        linked_sender: None,
        idle_compaction: None,
        retry_of_run_id: None,
        done_task_ids: None,
        fresh_context: None,
        output_schema: None,
        command_id: message.command_id,
        thread_id: message.thread_id,
        message_id: message.message_id,
        text: message.text,
        context: None,
        attachments: Vec::new(),
        title_seed: None,
        model_selection: None,
        source_plan_ref: None,
        restart_continuation_of_run_id: None,
        usage_limit_continuation_of_run_id: None,
        manual_continuation_of_run_id: None,
        steer_follow_up_of_run_id: None,
        steer_follow_up_after_run_ordinal: None,
        usage_limit_recovery_request_id: None,
        delivery_intent: None,
        explicit_queue: None,
        delegated_completion: None,
        dispatch_mode: message.dispatch_mode,
    }
}

/// A transfer between a parent and its child, taken over as it is written.
pub(crate) struct Transfer {
    pub kind: TransferType,
    pub source_point: SourcePoint,
    pub source_instance: ProviderInstanceId,
    pub target_thread_id: ThreadId,
    pub target_instance: ProviderInstanceId,
    pub target_run_id: Option<RunId>,
    pub created_by: Actor,
}

pub(crate) fn transfer(env: &Env, input: Transfer, now: Timestamp) -> ContextTransfer {
    let source_thread_id = input.source_point.thread_id.clone();
    let id = talia_prims::ids::context_transfer(
        input.kind.as_str(),
        source_thread_id.as_str(),
        input.target_thread_id.as_str(),
        &env.uuids.v4(),
    );
    ContextTransfer {
        id: ContextTransferId::new(id).expect("the id has a prefix"),
        r#type: input.kind,
        source_thread_id,
        target_thread_id: input.target_thread_id,
        source_point: input.source_point,
        base_point: None,
        source_provider_instance_id: Some(input.source_instance),
        source_token_usage: None,
        target_provider_instance_id: Some(input.target_instance),
        target_run_id: input.target_run_id,
        status: TransferStatus::Consumed,
        resolution: None,
        created_by: input.created_by,
        error: None,
        created_at: now,
        updated_at: now,
        consumed_at: Some(now),
    }
}
