//! Upstream's `OrchestrationV2<Name>` types as `<Name>`.

pub use talia_contracts::{
    ChatAttachment, CheckpointId, CheckpointScopeId, CommandId, ContextHandoffId,
    ContextTransferId, EventId, MessageId, ModelSelection, NodeId, PlanId, ProjectId,
    ProjectScript, ProviderApprovalDecision, ProviderDriverKind, ProviderInstanceId,
    ProviderInteractionMode, ProviderSessionId, ProviderThreadId, ProviderTurnId, RawEventId,
    RunAttemptId, RunId, RuntimeMode, RuntimeRequestId, ServerSettings, ThreadEnvMode, ThreadId,
    TurnItemId,
};
pub use talia_contracts::{
    DateTimeUtc as Timestamp, OrchestrationV2AppThread as Thread,
    OrchestrationV2Checkpoint as Checkpoint,
    OrchestrationV2CheckpointRollbackRequest as RollbackRequest,
    OrchestrationV2CheckpointScope as CheckpointScope, OrchestrationV2Command as ClientCommand,
    OrchestrationV2ContextHandoff as ContextHandoff,
    OrchestrationV2ContextTransfer as ContextTransfer,
    OrchestrationV2ConversationMessage as Message, OrchestrationV2ExecutionNode as Node,
    OrchestrationV2HistoricalMessage as HistoricalMessage,
    OrchestrationV2PendingBackgroundTask as PendingBackgroundTask,
    OrchestrationV2PlanArtifact as Plan,
    OrchestrationV2ProviderCapabilities as ProviderCapabilities,
    OrchestrationV2ProviderFailure as ProviderFailure,
    OrchestrationV2ProviderRetry as ProviderRetry,
    OrchestrationV2ProviderSession as ProviderSession,
    OrchestrationV2ProviderSessionDetached as ProviderSessionDetached,
    OrchestrationV2ProviderThread as ProviderThread, OrchestrationV2ProviderTurn as ProviderTurn,
    OrchestrationV2Run as Run, OrchestrationV2RunAttempt as RunAttempt,
    OrchestrationV2RunBackgroundWorkCancelled as RunBackgroundWorkCancelled,
    OrchestrationV2RunOutputSubmitted as RunOutputSubmitted, OrchestrationV2RunStatus as RunStatus,
    OrchestrationV2RuntimeRequest as RuntimeRequest, OrchestrationV2Subagent as Subagent,
    OrchestrationV2ThreadShell as ThreadShell, OrchestrationV2ThreadVisit as ThreadVisit,
    OrchestrationV2TurnItem as TurnItem, ThreadPullRequestLink as PullRequestLink,
};
