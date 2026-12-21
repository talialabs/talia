use crate::records::*;

/// Everything stored about one thread, or the part of it a read asked for.
///
/// Upstream's `OrchestrationV2ThreadProjection` without `visibleTurnItems` and
/// `updatedAt`. A read leaves the lists it was not asked for empty.
#[derive(Clone, Debug, PartialEq)]
pub struct ThreadRecords {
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
    pub turn_items: Vec<TurnItem>,
    pub checkpoint_scopes: Vec<CheckpointScope>,
    pub checkpoints: Vec<Checkpoint>,
    pub context_handoffs: Vec<ContextHandoff>,
    pub context_transfers: Vec<ContextTransfer>,
}

impl ThreadRecords {
    /// The thread without any of its lists.
    pub fn of(thread: Thread) -> Self {
        Self {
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
        }
    }
}

/// The lists of [`ThreadRecords`], as a read names them (`ProjectionRecordField`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RecordField {
    Runs,
    Attempts,
    Nodes,
    Subagents,
    ProviderSessions,
    ProviderThreads,
    ProviderTurns,
    RuntimeRequests,
    Messages,
    Plans,
    TurnItems,
    CheckpointScopes,
    Checkpoints,
    ContextHandoffs,
    ContextTransfers,
}
