//! Upstream's `OrchestrationV2ThreadProjection`.

use serde::Serialize;
pub use talia_contracts::OrchestrationV2ThreadProjectionVisibleTurnItemsItemVisibility as Visibility;
use talia_model::{
    Checkpoint, CheckpointScope, ContextHandoff, ContextTransfer, Message, Node, Plan,
    ProviderSession, ProviderThread, ProviderTurn, Run, RunAttempt, RuntimeRequest, Subagent,
    Thread, ThreadId, Timestamp, TurnItemId,
};

use crate::item::Item;

/// The records of one thread, and the rows a client draws.
///
/// The fields are in upstream's schema order: serialising this writes the
/// bytes upstream writes.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Projection {
    pub thread: Thread,
    pub runs: Vec<Run>,
    pub attempts: Vec<RunAttempt>,
    pub nodes: Vec<Node>,
    pub subagents: Vec<Subagent>,
    pub provider_sessions: Vec<ProviderSession>,
    pub provider_threads: Vec<ProviderThread>,
    pub provider_turns: Vec<ProviderTurn>,
    pub runtime_requests: Vec<RuntimeRequest>,
    pub messages: Vec<Message>,
    pub plans: Vec<Plan>,
    pub turn_items: Vec<Item>,
    pub checkpoint_scopes: Vec<CheckpointScope>,
    pub checkpoints: Vec<Checkpoint>,
    pub context_handoffs: Vec<ContextHandoff>,
    pub context_transfers: Vec<ContextTransfer>,
    pub visible_turn_items: Vec<VisibleItem>,
    pub updated_at: Timestamp,
}

/// One row of the timeline. An inherited row comes from a thread this one was
/// forked from.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VisibleItem {
    pub position: u64,
    pub visibility: Visibility,
    pub source_thread_id: ThreadId,
    pub source_item_id: TurnItemId,
    pub item: Item,
}

impl VisibleItem {
    /// A row of the item's own thread.
    pub fn local(position: usize, item: Item) -> Self {
        Self {
            position: position as u64,
            visibility: Visibility::Local,
            source_thread_id: crate::item::thread_id(&item).clone(),
            source_item_id: crate::item::id(&item).clone(),
            item,
        }
    }
}

impl Projection {
    /// The thread with every list empty.
    pub fn of(thread: Thread) -> Self {
        Self {
            updated_at: thread.updated_at,
            thread,
            runs: Vec::new(),
            attempts: Vec::new(),
            nodes: Vec::new(),
            subagents: Vec::new(),
            provider_sessions: Vec::new(),
            provider_threads: Vec::new(),
            provider_turns: Vec::new(),
            runtime_requests: Vec::new(),
            messages: Vec::new(),
            plans: Vec::new(),
            turn_items: Vec::new(),
            checkpoint_scopes: Vec::new(),
            checkpoints: Vec::new(),
            context_handoffs: Vec::new(),
            context_transfers: Vec::new(),
            visible_turn_items: Vec::new(),
        }
    }
}
