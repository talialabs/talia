use crate::records::*;

/// Everything stored about one thread, or the part of it a read asked for.
///
/// Upstream's `OrchestrationV2ThreadProjection` without `visibleTurnItems` and
/// `updatedAt`. A read leaves the lists it was not asked for empty.
#[derive(Clone, Debug, Default, PartialEq)]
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
