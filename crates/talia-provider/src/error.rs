use std::sync::Arc;

use talia_model::*;

pub type Cause = Arc<dyn std::error::Error + Send + Sync>;

/// `ProviderAdapterError`. The messages are upstream's: some are stored in the
/// thread and shown to the user.
#[derive(Clone, Debug, thiserror::Error)]
pub enum AdapterError {
    #[error("Failed to read {driver} provider capabilities.")]
    Capabilities {
        driver: ProviderDriverKind,
        #[source]
        cause: Option<Cause>,
    },
    #[error("Failed to open {driver} provider session {session}.")]
    OpenSession {
        driver: ProviderDriverKind,
        session: ProviderSessionId,
        requires_sign_in: bool,
        #[source]
        cause: Option<Cause>,
    },
    #[error("Failed to close {driver} provider session {session}.")]
    CloseSession {
        driver: ProviderDriverKind,
        session: ProviderSessionId,
        #[source]
        cause: Option<Cause>,
    },
    #[error("Failed to resume {driver} provider thread {thread}.")]
    ResumeThread {
        driver: ProviderDriverKind,
        session: ProviderSessionId,
        thread: ProviderThreadId,
        #[source]
        cause: Option<Cause>,
    },
    #[error("{detail}")]
    ThreadInUse {
        driver: ProviderDriverKind,
        thread: ProviderThreadId,
        detail: String,
    },
    #[error("This provider cannot resume without a new message. Send a message to continue.")]
    ResumeUnsupported {
        driver: ProviderDriverKind,
        thread: ProviderThreadId,
    },
    #[error(
        "This provider does not support /compact. Start a new thread to continue with a fresh context."
    )]
    CompactionUnsupported {
        driver: ProviderDriverKind,
        thread: ProviderThreadId,
    },
    #[error("Failed to ensure {driver} provider thread for app thread {thread}.")]
    EnsureThread {
        driver: ProviderDriverKind,
        thread: ThreadId,
        #[source]
        cause: Option<Cause>,
    },
    #[error("Failed to read {driver} provider thread snapshot {thread}.")]
    ReadThreadSnapshot {
        driver: ProviderDriverKind,
        thread: ProviderThreadId,
        #[source]
        cause: Option<Cause>,
    },
    #[error("Failed to roll back {driver} provider thread {thread}.")]
    RollbackThread {
        driver: ProviderDriverKind,
        thread: ProviderThreadId,
        checkpoint: Option<CheckpointId>,
        #[source]
        cause: Option<Cause>,
    },
    #[error("Failed to fork {driver} provider thread {thread}.")]
    ForkThread {
        driver: ProviderDriverKind,
        thread: ProviderThreadId,
        #[source]
        cause: Option<Cause>,
    },
    #[error("Failed to start run {run} on {driver} provider thread {provider_thread}.")]
    TurnStart {
        driver: ProviderDriverKind,
        thread: ThreadId,
        provider_thread: ProviderThreadId,
        run: RunId,
        /// The prompt never reached the agent, so sending it again is safe.
        refused_before_prompt: bool,
        #[source]
        cause: Option<Cause>,
    },
    #[error("{driver} provider thread {thread} does not support active-run steering.")]
    SteerUnsupported {
        driver: ProviderDriverKind,
        thread: ProviderThreadId,
    },
    /// The turn ended before the steer reached it; the text starts a new turn.
    #[error("the provider declined the steer for turn {turn}")]
    SteerDeclined {
        driver: ProviderDriverKind,
        thread: ProviderThreadId,
        turn: ProviderTurnId,
    },
    #[error("Failed to steer active run {turn} on {driver} provider thread {thread}.")]
    Steer {
        driver: ProviderDriverKind,
        thread: ProviderThreadId,
        turn: ProviderTurnId,
        #[source]
        cause: Option<Cause>,
    },
    #[error("Failed to interrupt {driver} provider turn {turn}.")]
    Interrupt {
        driver: ProviderDriverKind,
        thread: ProviderThreadId,
        turn: ProviderTurnId,
        #[source]
        cause: Option<Cause>,
    },
    #[error("The {driver} provider did not confirm stopping turn {turn} within {timeout_ms} ms.")]
    InterruptTimeout {
        driver: ProviderDriverKind,
        thread: ProviderThreadId,
        turn: ProviderTurnId,
        timeout_ms: u64,
    },
    #[error("Failed to respond to {driver} runtime request {request}.")]
    RespondToRequest {
        driver: ProviderDriverKind,
        request: RuntimeRequestId,
        #[source]
        cause: Option<Cause>,
    },
    #[error("Failed while streaming {driver} provider session {session} events.")]
    EventStream {
        driver: ProviderDriverKind,
        session: ProviderSessionId,
        detached_thread: Option<ThreadId>,
        /// The server ended the session itself, so this is not an agent failure.
        raised_by_server: bool,
        #[source]
        cause: Option<Cause>,
    },
    #[error("{driver} provider protocol error: {detail}.")]
    Protocol {
        driver: ProviderDriverKind,
        detail: String,
        /// `previous_turn_active` or `attachment_unreadable`.
        reason: Option<&'static str>,
        payload: Option<serde_json::Value>,
        #[source]
        cause: Option<Cause>,
    },
    #[error("No running {driver} session owns this thread.")]
    SessionStopped { driver: ProviderDriverKind },
}
