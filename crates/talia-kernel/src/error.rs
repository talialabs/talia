use std::sync::Arc;

use talia_model::*;

/// The error underneath. Shared, because one failure can reach several waiters.
pub type Cause = Arc<dyn std::error::Error + Send + Sync>;

pub fn cause(error: impl Into<Box<dyn std::error::Error + Send + Sync>>) -> Cause {
    Arc::from(error.into())
}

/// `OrchestratorV2Error` (`Orchestrator.ts:295-493`). The messages reach the
/// user; the RPC layer turns the variants into the errors of the contract.
#[derive(Clone, Debug, thiserror::Error)]
pub enum DispatchError {
    #[error("Failed to dispatch orchestration command {command_type} ({command_id}).")]
    Dispatch {
        command_id: CommandId,
        command_type: &'static str,
        #[source]
        cause: Option<Cause>,
    },
    /// The command is not allowed now. A refusal by `decide` is recorded in the
    /// receipt, so the same command id answers `PreviouslyRejected` afterwards;
    /// the caller gets it as `Dispatch` unless the command may have files.
    #[error("Orchestration command {command_type} ({command_id}) was rejected before commit.")]
    Rejected {
        command_id: CommandId,
        command_type: &'static str,
        #[source]
        cause: Option<Cause>,
    },
    #[error("Thread {thread_id} already exists. Use a new thread id.")]
    ThreadExists {
        command_id: CommandId,
        thread_id: ThreadId,
    },
    #[error("Failed to load orchestration projection for thread {thread_id}.")]
    Projection {
        thread_id: ThreadId,
        #[source]
        cause: Option<Cause>,
    },
    #[error("Failed while streaming orchestration domain events.")]
    EventStream {
        #[source]
        cause: Option<Cause>,
    },
    #[error("Provider adapter failed while dispatching orchestration command {command_id}.")]
    Adapter {
        command_id: CommandId,
        provider_instance_id: ProviderInstanceId,
        #[source]
        cause: Option<Cause>,
    },
    /// The uploaded files of a command could not be made the thread's
    /// (`AttachmentClaimError`).
    #[error("{message}")]
    Attachment {
        message: String,
        #[source]
        cause: Option<Cause>,
    },
    /// Only the thread's records show that the command needs
    /// `providers:manage`, which the caller lacks
    /// (`EnvironmentAuthorizationError`).
    #[error("The authenticated token is missing required scope: providers:manage.")]
    ProvidersManageRequired,
    /// `ThreadManagementProviderInstanceDisabledError`
    #[error("Provider instance \"{instance_id}\" is disabled for project {project_id}.")]
    ProviderDisabled {
        instance_id: ProviderInstanceId,
        project_id: ProjectId,
    },
    #[error(
        "This subagent is run by its provider and cannot take messages. Message the parent thread instead."
    )]
    SubagentReadOnly {
        command_id: CommandId,
        thread_id: ThreadId,
    },
    #[error("{}", moved(label, *departed))]
    ThreadMoved {
        command_id: CommandId,
        thread_id: ThreadId,
        label: String,
        /// False while the move is still running.
        departed: bool,
    },
    #[error(
        "Thread {thread_id} now runs in {}/{} mode, above what this caller may change.",
        name(runtime_mode),
        name(interaction_mode)
    )]
    AboveModeLimit {
        command_id: CommandId,
        thread_id: ThreadId,
        /// `runtime` or `interaction`.
        mode: &'static str,
        runtime_mode: RuntimeMode,
        interaction_mode: ProviderInteractionMode,
    },
    #[error(
        "Thread {thread_id} has an active turn. Wait for it to finish, then retry the provider selection change."
    )]
    SelectionBusy {
        command_id: CommandId,
        thread_id: ThreadId,
    },
    /// Not recorded in the receipt: the sender may try again after the answer.
    /// `message` comes from `orchestratorMcpQuestionBlocksSend`.
    #[error("{message}")]
    SteerBlockedByQuestion {
        command_id: CommandId,
        thread_id: ThreadId,
        request_ids: Vec<RuntimeRequestId>,
        message: String,
    },
    /// `message` comes from `managedRuntimeModeCeilingMessage`.
    #[error("{message}")]
    AboveCeiling {
        command_id: CommandId,
        thread_id: ThreadId,
        message: String,
    },
    #[error("Command {command_id} was previously rejected: {detail}")]
    PreviouslyRejected {
        command_id: CommandId,
        command_type: &'static str,
        detail: String,
    },
    #[error(
        "Command {command_id} was already handled for thread {receipt_thread_id} and cannot be replayed for {command_thread_id}."
    )]
    CommandIdConflict {
        command_id: CommandId,
        command_type: &'static str,
        receipt_thread_id: ThreadId,
        command_thread_id: ThreadId,
    },
}

impl DispatchError {
    pub fn rejected(command: &Command, why: impl Into<String>) -> Self {
        Self::Rejected {
            command_id: command.command_id().clone(),
            command_type: command.kind(),
            cause: Some(cause(why.into())),
        }
    }

    pub fn failed(command: &Command, error: Cause) -> Self {
        Self::Dispatch {
            command_id: command.command_id().clone(),
            command_type: command.kind(),
            cause: Some(error),
        }
    }
}

fn moved(label: &str, departed: bool) -> String {
    if departed {
        format!("This thread moved to {label}. Continue it there.")
    } else {
        format!("This thread is moving to {label}.")
    }
}

/// A closed set's member as it is on the wire.
fn name(value: &impl serde::Serialize) -> String {
    match serde_json::to_value(value) {
        Ok(serde_json::Value::String(text)) => text,
        _ => String::new(),
    }
}
