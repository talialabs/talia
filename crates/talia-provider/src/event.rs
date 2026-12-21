use talia_model::*;

/// `ProviderAdapterEvent` (`ProviderAdapter.ts`). Every event of one adapter has
/// the same driver, so the envelope upstream repeats is on the session instead.
#[derive(Clone, Debug, PartialEq)]
pub enum AdapterEvent {
    AppThreadCreated {
        thread: Box<Thread>,
        create_only: bool,
    },
    SessionUpdated(Box<ProviderSession>),
    ThreadUpdated {
        thread: Box<ProviderThread>,
        pending_background_work: Option<bool>,
        session_scoped: bool,
        retained_native_turn_ids: Option<Vec<String>>,
    },
    ModelSelectionUpdated {
        thread: ThreadId,
        instance: ProviderInstanceId,
        model: Option<(String, String)>,
        changes: Vec<SelectionChange>,
    },
    TurnUpdated {
        thread: Option<ThreadId>,
        turn: Box<ProviderTurn>,
        retained_requests: Option<Vec<RuntimeRequestId>>,
    },
    NodeUpdated(Box<Node>),
    SubagentUpdated {
        subagent: Box<Subagent>,
        session_scoped: bool,
    },
    MessageUpdated(Box<Message>),
    TurnItemUpdated {
        item: Box<TurnItem>,
        rate_limited: Option<bool>,
        retry_model: Option<String>,
        session_scoped: bool,
    },
    SteerUpdated {
        thread: ThreadId,
        run: RunId,
        message: MessageId,
        status: SteerStatus,
        at_prompt_start: bool,
    },
    BackgroundWorkUpdated {
        turn: ProviderTurnId,
        pending: bool,
    },
    BackgroundWorkLost {
        thread: ThreadId,
        provider_thread: ProviderThreadId,
        tasks: Vec<PendingBackgroundTask>,
    },
    CommandOutput {
        thread: ThreadId,
        item: TurnItemId,
        chunk: String,
        replace: bool,
    },
    PromptSuggestion {
        thread: ThreadId,
        run: RunId,
        text: String,
    },
    RuntimeRequestUpdated {
        thread: Option<ThreadId>,
        request: Box<RuntimeRequest>,
    },
    PlanUpdated(Box<Plan>),
    /// The turn is over. Exactly one per turn, always the last event of it.
    TurnTerminal {
        provider_thread: ProviderThreadId,
        turn: ProviderTurnId,
        run_ordinal: i64,
        status: TerminalStatus,
        disposition: Disposition,
        /// The agent dropped the prompt before persisting it.
        prompt_dropped: bool,
        retained_requests: Option<Vec<RuntimeRequestId>>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SelectionChange {
    pub id: String,
    pub from: String,
    pub to: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SteerStatus {
    Pending,
    Completed,
    Cancelled,
}

/// Whether the native thread can take another turn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Disposition {
    Reusable,
    Broken,
}

#[derive(Clone, Debug, PartialEq)]
pub enum TerminalStatus {
    Completed { reason: Option<String> },
    Interrupted { reason: Option<String> },
    Cancelled { reason: Option<String> },
    Failed(Box<TurnFailure>),
}

#[derive(Clone, Debug, PartialEq)]
pub struct TurnFailure {
    pub failure: ProviderFailure,
    pub item_ordinal: i64,
    pub item_id: Option<TurnItemId>,
    pub rate_limited: Option<bool>,
    pub model_cooldown: Option<ModelCooldown>,
    pub retry: Option<ProviderRetry>,
    pub retry_started_at: Option<Timestamp>,
    pub child_turns_continue: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelCooldown {
    pub reset_at: Option<String>,
    pub window_id: Option<String>,
    /// Outer `None`: not reported.
    pub account_reset_at: Option<Option<String>>,
}
