//! The records a capture writes, and the names of their git refs.

use sha2::{Digest as _, Sha256};
use talia_contracts::{
    CheckpointRef, OrchestrationV2CheckpointFileSummary as FileSummary,
    OrchestrationV2CheckpointScopeKind as ScopeKind, OrchestrationV2CheckpointStatus as Status,
    OrchestrationV2TurnItemCheckpoint, OrchestrationV2TurnItemStatus,
};
use talia_kernel::RootScopeInput;
use talia_model::*;

/// `checkpointRefForScopeOrdinal`
pub fn ref_of(scope: &CheckpointScopeId, ordinal: u64) -> String {
    talia_git::checkpoint_ref(scope.as_str(), ordinal)
}

/// The same for a thread that was imported from another server. That one goes
/// on naming its checkpoints [`ref_of`] in the same repository, so this server
/// has names of its own.
pub fn imported_ref_of(scope: &CheckpointScopeId, ordinal: u64) -> String {
    talia_git::checkpoint_ref(&format!("{scope}:imported"), ordinal)
}

/// How the folder was before a rewind, while one is under way. `name` is any
/// checkpoint of the scope. When a rewind left one, the next adds `-2` and so on.
pub fn pre_rewind_ref(name: &str) -> String {
    let scope = name
        .rsplit_once("ordinal/")
        .map_or(name, |(scope, _)| scope);
    format!("{scope}pre-rewind")
}

/// There once the files are back that the rewind `request` asked for, until it is
/// recorded.
pub fn rewound_ref(name: &str, request: &str) -> String {
    let request: String = Sha256::digest(request.as_bytes())
        .iter()
        .take(8)
        .map(|byte| format!("{byte:02x}"))
        .collect();
    format!("{}-done-{request}", pre_rewind_ref(name))
}

/// `makeRootRunScope`. Fails only when the folder's name is blank.
pub fn root_scope(
    input: RootScopeInput,
) -> Result<CheckpointScope, talia_contracts::BlankStringError> {
    Ok(CheckpointScope {
        id: derive::checkpoint_scope(&input.thread_id, "root"),
        thread_id: input.thread_id,
        run_id: Some(input.run_id),
        node_id: input.root_node_id,
        parent_scope_id: None,
        provider_thread_id: Some(input.provider_thread_id),
        kind: ScopeKind::RootRun,
        ordinal_within_parent: 0,
        advances_app_run_count: true,
        cwd: talia_contracts::NonBlankString::new(input.cwd)?,
        label: None,
        repository_path: None,
        created_at: input.created_at,
    })
}

/// Which checkpoint of a scope, and for whom it is taken.
#[derive(Clone, Copy)]
pub struct Place<'a> {
    pub scope: &'a CheckpointScope,
    pub ordinal: u64,
    pub run_id: Option<&'a RunId>,
    pub node_id: &'a NodeId,
    pub app_run_ordinal: Option<u64>,
    pub captured_at: Timestamp,
}

/// `makeCheckpoint`, under the ref `name`. A baseline (no run) names no parent.
pub fn checkpoint(
    place: Place<'_>,
    name: String,
    status: Status,
    files: Vec<FileSummary>,
) -> Checkpoint {
    let id = |ordinal: u64| derive::checkpoint(&place.scope.id, &ordinal.to_string());
    let parent = place.run_id.and(place.ordinal.checked_sub(1));
    Checkpoint {
        id: id(place.ordinal),
        thread_id: place.scope.thread_id.clone(),
        scope_id: place.scope.id.clone(),
        run_id: place.run_id.cloned(),
        node_id: place.node_id.clone(),
        parent_checkpoint_id: parent.map(id),
        ordinal_within_scope: place.ordinal,
        app_run_ordinal: place.app_run_ordinal,
        r#ref: CheckpointRef::new(name).expect("a ref has a prefix"),
        conversation_only: None,
        status,
        files,
        files_total: None,
        captured_at: place.captured_at,
    }
}

/// `makeCheckpointTurnItem`: the row of the changed files in the conversation.
pub fn turn_item(
    run: &Run,
    root_node: &Node,
    provider_thread: &ProviderThread,
    checkpoint: &Checkpoint,
    completed_at: Timestamp,
) -> TurnItem {
    let native_id = format!("checkpoint:{}", checkpoint.id);
    TurnItem::Checkpoint(Box::new(OrchestrationV2TurnItemCheckpoint {
        deferred_work: None,
        tool_non_execution_kind: None,
        tool_surface: None,
        tool_icon: None,
        tool_source: None,
        id: derive::turn_item_from_provider_item(&provider_thread.driver, &native_id),
        thread_id: run.thread_id.clone(),
        run_id: Some(run.id.clone()),
        node_id: Some(root_node.id.clone()),
        provider_thread_id: Some(provider_thread.id.clone()),
        provider_turn_id: root_node.provider_turn_id.clone(),
        native_item_ref: None,
        parent_item_id: None,
        ordinal: run.ordinal * 100 + 99,
        status: OrchestrationV2TurnItemStatus::Completed,
        title: None,
        started_at: Some(completed_at),
        completed_at: Some(completed_at),
        updated_at: completed_at,
        r#type: Default::default(),
        checkpoint_id: checkpoint.id.clone(),
        scope_id: checkpoint.scope_id.clone(),
        files: checkpoint.files.clone(),
        files_total: None,
        files_omitted: None,
    }))
}
