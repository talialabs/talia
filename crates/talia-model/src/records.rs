//! Placeholders for the records of upstream's `contracts/src/orchestrationV2.ts`.
//!
//! Each will be `pub use talia_contracts::OrchestrationV2<Name> as <Name>`. Until
//! then a record is its JSON object. Do not build on the accessors here: write
//! code that needs fields once `talia-contracts` is merged.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

macro_rules! records {
    ($($(#[$doc:meta])* $name:ident),* $(,)?) => {$(
        $(#[$doc])*
        #[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name(pub Map<String, Value>);

        impl $name {
            pub fn id(&self) -> &str {
                self.0.get("id").and_then(Value::as_str).unwrap_or_default()
            }
        }
    )*};
}

records!(
    /// `OrchestrationV2AppThread`
    Thread,
    /// `ThreadPullRequestLink`
    PullRequestLink,
    /// `OrchestrationV2ThreadVisit`
    ThreadVisit,
    Run,
    /// `OrchestrationV2RunBackgroundWorkCancelled`
    RunBackgroundWorkCancelled,
    /// `OrchestrationV2RunOutputSubmitted`
    RunOutputSubmitted,
    RunAttempt,
    /// `OrchestrationV2ExecutionNode`
    Node,
    Subagent,
    ProviderSession,
    ProviderSessionDetached,
    ProviderThread,
    ProviderTurn,
    RuntimeRequest,
    /// `OrchestrationV2ConversationMessage`
    Message,
    TurnItem,
    /// `OrchestrationV2PlanArtifact`
    Plan,
    CheckpointScope,
    Checkpoint,
    /// `OrchestrationV2CheckpointRollbackRequest`
    RollbackRequest,
    ContextHandoff,
    ContextTransfer,
    /// `OrchestrationV2ProviderFailure`
    ProviderFailure,
    /// `OrchestrationV2ProviderRetry`
    ProviderRetry,
    /// `OrchestrationV2ProviderCapabilities`
    ProviderCapabilities,
    /// `OrchestrationV2PendingBackgroundTask`
    PendingBackgroundTask,
    /// `OrchestrationV2HistoricalMessage`
    HistoricalMessage,
    /// `ModelSelection` of `contracts/src/modelSelection.ts`
    ModelSelection,
    /// `ChatAttachment` of `contracts/src/chatAttachment.ts`
    ChatAttachment,
    /// `ServerSettings` of `contracts/src/settings.ts`
    ServerSettings,
);
