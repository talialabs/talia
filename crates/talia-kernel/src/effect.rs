use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use talia_model::*;
use tokio_util::sync::CancellationToken;

use crate::error::Cause;
use crate::launches::LaunchSlot;

/// Work a command asks for and that runs after it committed
/// (`EffectOutbox.ts:36-147`). Stored as JSON in the outbox.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum EffectRequest {
    #[serde(rename = "provider-runtime.continue", rename_all = "camelCase")]
    RuntimeContinue {
        source_run_id: RunId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        process_loss_count: Option<u64>,
        /// `provider_exit`, or absent after a server restart.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cause: Option<String>,
    },
    #[serde(rename = "provider-session.detach", rename_all = "camelCase")]
    SessionDetach {
        provider_session_id: ProviderSessionId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        detail: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        revoke_mcp_credential: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        handoff_provider_thread: Option<Box<ProviderThread>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        handoff_run_id: Option<RunId>,
    },
    #[serde(
        rename = "provider-session.apply-model-selection",
        rename_all = "camelCase"
    )]
    ApplyModelSelection {
        provider_session_id: ProviderSessionId,
        provider_thread_id: ProviderThreadId,
        model_selection: ModelSelection,
    },
    #[serde(rename = "provider-session.apply-thread-title")]
    ApplyThreadTitle { title: String },
    #[serde(rename = "provider-turn.start", rename_all = "camelCase")]
    TurnStart { run_id: RunId },
    #[serde(rename = "provider-turn.interrupt", rename_all = "camelCase")]
    TurnInterrupt {
        provider_session_id: ProviderSessionId,
        provider_thread_id: ProviderThreadId,
        provider_turn_id: ProviderTurnId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        subagent: Option<SubagentTarget>,
    },
    #[serde(rename = "provider-turn.steer", rename_all = "camelCase")]
    TurnSteer {
        provider_session_id: ProviderSessionId,
        provider_thread_id: ProviderThreadId,
        provider_turn_id: ProviderTurnId,
        message_id: MessageId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model_selection: Option<ModelSelection>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        steer_follow_up_after_run_ordinal: Option<u64>,
    },
    #[serde(rename = "provider-turn.restart", rename_all = "camelCase")]
    TurnRestart {
        provider_session_id: ProviderSessionId,
        provider_thread_id: ProviderThreadId,
        provider_turn_id: ProviderTurnId,
        interrupted_attempt_id: RunAttemptId,
        run_id: RunId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        session_transition: Option<SessionTransition>,
    },
    #[serde(rename = "runtime-request.respond", rename_all = "camelCase")]
    RequestRespond {
        provider_session_id: ProviderSessionId,
        request_id: RuntimeRequestId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        decision: Option<ProviderApprovalDecision>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        feedback: Option<String>,
        /// `ProviderUserInputAnswers`
        #[serde(default, skip_serializing_if = "Option::is_none")]
        answers: Option<Value>,
    },
    #[serde(rename = "provider-thread.rollback", rename_all = "camelCase")]
    ThreadRollback {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        restore_files: Option<bool>,
        provider_thread_id: ProviderThreadId,
        checkpoint_id: CheckpointId,
        scope_id: CheckpointScopeId,
    },
    #[serde(rename = "checkpoint.capture", rename_all = "camelCase")]
    CheckpointCapture {
        run_id: RunId,
        scope_id: CheckpointScopeId,
    },
    #[serde(rename = "scheduled-tasks.cleanup")]
    ScheduledTasksCleanup,
    #[serde(rename = "terminal.cleanup")]
    TerminalCleanup,
    #[serde(rename = "preview.cleanup")]
    PreviewCleanup,
    #[serde(rename = "attachment.cleanup", rename_all = "camelCase")]
    AttachmentCleanup {
        attachment_ids: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        skip_referenced: Option<bool>,
    },
    #[serde(rename = "thread-content.purge")]
    ThreadContentPurge,
    #[serde(rename = "thread-title.generate")]
    TitleGenerate { kind: TitleKind },
    #[serde(rename = "delegated-tasks.stop")]
    DelegatedTasksStop {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubagentTarget {
    pub id: NodeId,
    pub native_task_id: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum SessionTransition {
    #[serde(rename_all = "camelCase")]
    Replace {
        replacement_provider_session_id: ProviderSessionId,
    },
    Detach,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum TitleKind {
    #[serde(rename_all = "camelCase")]
    Initial {
        message_id: MessageId,
    },
    Regenerate,
}

/// Every lane has its own workers, so a stuck turn cannot hold up a Stop.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Lane {
    Control,
    Turns,
    Titles,
    Housekeeping,
}

/// Type, lane, and whether the effect is repeated after the process died.
/// The others are cancelled then: they were for an agent process that is gone.
const KINDS: &[(&str, Lane, bool)] = &[
    ("provider-turn.interrupt", Lane::Control, false),
    ("runtime-request.respond", Lane::Control, false),
    ("provider-session.detach", Lane::Control, true),
    (
        "provider-session.apply-model-selection",
        Lane::Control,
        false,
    ),
    ("provider-session.apply-thread-title", Lane::Control, false),
    ("delegated-tasks.stop", Lane::Control, true),
    ("provider-turn.start", Lane::Turns, false),
    ("provider-turn.restart", Lane::Turns, false),
    ("provider-turn.steer", Lane::Turns, false),
    ("provider-runtime.continue", Lane::Turns, true),
    ("thread-title.generate", Lane::Titles, true),
    ("checkpoint.capture", Lane::Housekeeping, true),
    ("provider-thread.rollback", Lane::Housekeeping, true),
    ("scheduled-tasks.cleanup", Lane::Housekeeping, true),
    ("terminal.cleanup", Lane::Housekeeping, true),
    ("preview.cleanup", Lane::Housekeeping, true),
    ("attachment.cleanup", Lane::Housekeeping, true),
    ("thread-content.purge", Lane::Housekeeping, true),
];

impl Lane {
    pub const ALL: [Self; 4] = [Self::Control, Self::Turns, Self::Titles, Self::Housekeeping];

    /// The effect types this lane's workers claim.
    pub fn types(self) -> impl Iterator<Item = &'static str> {
        KINDS
            .iter()
            .filter(move |(_, lane, _)| *lane == self)
            .map(|(kind, ..)| *kind)
    }

    pub fn of(kind: &str) -> Option<Self> {
        KINDS.iter().find(|row| row.0 == kind).map(|row| row.1)
    }
}

impl EffectRequest {
    pub fn types() -> impl Iterator<Item = &'static str> {
        KINDS.iter().map(|(kind, ..)| *kind)
    }

    /// `REPLAY_SAFE_EFFECT_TYPES_AFTER_PROCESS_LOSS`
    pub fn is_replay_safe(kind: &str) -> bool {
        KINDS.iter().any(|row| row.0 == kind && row.2)
    }

    pub fn kind(&self) -> &'static str {
        match self {
            Self::RuntimeContinue { .. } => "provider-runtime.continue",
            Self::SessionDetach { .. } => "provider-session.detach",
            Self::ApplyModelSelection { .. } => "provider-session.apply-model-selection",
            Self::ApplyThreadTitle { .. } => "provider-session.apply-thread-title",
            Self::TurnStart { .. } => "provider-turn.start",
            Self::TurnInterrupt { .. } => "provider-turn.interrupt",
            Self::TurnSteer { .. } => "provider-turn.steer",
            Self::TurnRestart { .. } => "provider-turn.restart",
            Self::RequestRespond { .. } => "runtime-request.respond",
            Self::ThreadRollback { .. } => "provider-thread.rollback",
            Self::CheckpointCapture { .. } => "checkpoint.capture",
            Self::ScheduledTasksCleanup => "scheduled-tasks.cleanup",
            Self::TerminalCleanup => "terminal.cleanup",
            Self::PreviewCleanup => "preview.cleanup",
            Self::AttachmentCleanup { .. } => "attachment.cleanup",
            Self::ThreadContentPurge => "thread-content.purge",
            Self::TitleGenerate { .. } => "thread-title.generate",
            Self::DelegatedTasksStop { .. } => "delegated-tasks.stop",
        }
    }
}

/// An effect to store. Ids are `effect:<command id>:<what>`; storing one twice
/// is a no-op, so the id is what makes a retry safe.
#[derive(Clone, Debug, PartialEq)]
pub struct PendingEffect {
    pub id: String,
    pub command_id: CommandId,
    pub thread_id: ThreadId,
    pub request: EffectRequest,
    pub available_at: Option<Timestamp>,
}

#[derive(Clone, Debug, thiserror::Error)]
#[error("{message}")]
pub struct EffectError {
    pub message: String,
    /// False ends the effect as failed without another attempt.
    pub retry: bool,
    #[source]
    pub cause: Option<Cause>,
}

/// Runs one effect type. Registered by the crate that owns the work.
#[async_trait]
pub trait EffectHandler: Send + Sync {
    /// `will_retry` is false on the last attempt: then the handler records the
    /// failure itself. `cancelled` fires when a command cancelled the effect.
    ///
    /// Upstream interrupts a cancelled effect at once. Here the handler ends it:
    /// after `cancelled` it does nothing new, cleans up and returns, with any
    /// result. The engine drops the call if it has not returned after 5 seconds,
    /// and when the server stops, so what must not leak needs a drop guard.
    async fn execute(
        &self,
        effect: &PendingEffect,
        will_retry: bool,
        cancelled: CancellationToken,
    ) -> Result<(), EffectError>;

    /// The same for a handler that may wait long before it begins, and gives
    /// its worker's place back meanwhile.
    async fn execute_in_slot(
        &self,
        effect: &PendingEffect,
        will_retry: bool,
        cancelled: CancellationToken,
        _slot: LaunchSlot,
    ) -> Result<(), EffectError> {
        self.execute(effect, will_retry, cancelled).await
    }
}
