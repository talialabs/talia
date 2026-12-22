//! Why a launch failed, and how that reaches the client (`ws.ts:3805-3934`).

use serde_json::{Map, Value, json};
use talia_kernel::{Cause, DispatchError, ReadError, WorktreeRefusal};
use talia_model::{CommandId, ProjectId, ProviderInstanceId};

#[derive(Debug, thiserror::Error)]
pub enum LaunchError {
    /// `ThreadLaunchError`: one step of the launch failed.
    #[error("Thread launch {command_id} failed during {operation}.")]
    Operation {
        command_id: CommandId,
        /// Upstream's name of the step.
        operation: &'static str,
        #[source]
        cause: Underlying,
    },
    /// `ThreadManagementProviderInstanceDisabledError`
    #[error("Provider instance \"{instance_id}\" is disabled for project {project_id}.")]
    ProviderDisabled {
        instance_id: ProviderInstanceId,
        project_id: ProjectId,
    },
    /// A part of upstream's launch this server does not have yet.
    #[error("{0}")]
    Unbuilt(&'static str),
    /// The worktree cannot be made; nothing was stored.
    #[error(transparent)]
    Refused(WorktreeRefusal),
    /// The preparation was cancelled, or its run was stopped.
    #[error("Worktree setup cancelled.")]
    Cancelled,
    /// `AttachmentClaimError`
    #[error("{0}")]
    Attachment(String),
    /// The server stopped before the launch ended.
    #[error("The server is stopping.")]
    Stopped,
}

/// The error under a failed step.
#[derive(Debug, thiserror::Error)]
pub enum Underlying {
    /// Upstream fails with a bare sentence.
    #[error("{0}")]
    Text(&'static str),
    /// The project's repository is not there yet.
    #[error("{0}")]
    Cloning(&'static str),
    #[error(transparent)]
    Dispatch(Box<DispatchError>),
    #[error(transparent)]
    Port(Cause),
}

impl From<DispatchError> for Underlying {
    fn from(error: DispatchError) -> Self {
        Self::Dispatch(Box::new(error))
    }
}

impl LaunchError {
    /// `OrchestrationV2ThreadLaunchError`, encoded.
    pub fn wire(&self, command_id: &CommandId, project_id: &ProjectId) -> Value {
        let mut error = Map::new();
        error.insert("_tag".into(), "OrchestrationV2ThreadLaunchError".into());
        error.insert("commandId".into(), command_id.as_str().into());
        error.insert("projectId".into(), project_id.as_str().into());
        match self {
            Self::Operation { cause, .. } => {
                error.insert("message".into(), "Failed to launch thread".into());
                error.insert(
                    "cause".into(),
                    json!({
                        "name": "ThreadLaunchError",
                        "message": self.to_string(),
                        "cause": defect(cause),
                    }),
                );
                if matches!(cause, Underlying::Dispatch(error) if matches!(**error, DispatchError::ThreadExists { .. }))
                {
                    error.insert("threadIdTaken".into(), true.into());
                }
            }
            Self::ProviderDisabled { .. } | Self::Attachment(_) => {
                let name = match self {
                    Self::Attachment(_) => "AttachmentClaimError",
                    _ => "ThreadManagementProviderInstanceDisabledError",
                };
                error.insert("message".into(), self.to_string().into());
                error.insert(
                    "cause".into(),
                    json!({ "name": name, "message": self.to_string() }),
                );
            }
            Self::Refused(refusal) => {
                let mut cause = json!({ "name": refusal.name, "message": refusal.message });
                if let Some(under) = &refusal.cause {
                    cause["cause"] = under.clone();
                }
                error.insert("message".into(), refusal.message.as_str().into());
                error.insert("cause".into(), cause);
            }
            Self::Unbuilt(_) | Self::Stopped | Self::Cancelled => {
                error.insert("message".into(), self.to_string().into());
            }
        }
        Value::Object(error)
    }
}

/// An error as `Schema.Defect` writes it: the name, the message and the cause
/// of a typed error, and a sentence as a string.
fn defect(cause: &Underlying) -> Value {
    match cause {
        Underlying::Text(text) => (*text).into(),
        Underlying::Cloning(why) => json!({
            "name": "OrchestrationDispatchCommandError",
            "message": why,
        }),
        Underlying::Dispatch(error) => dispatch_defect(error),
        Underlying::Port(error) => source_defect(error.as_ref()),
    }
}

fn dispatch_defect(error: &DispatchError) -> Value {
    let name = match error {
        DispatchError::Dispatch { .. } => "OrchestratorDispatchError",
        DispatchError::Rejected { .. } => "OrchestratorCommandRejectedError",
        DispatchError::ThreadExists { .. } => "OrchestratorThreadAlreadyExistsError",
        DispatchError::Projection { .. } => "OrchestratorProjectionError",
        DispatchError::EventStream { .. } => "OrchestratorDomainEventStreamError",
        DispatchError::Adapter { .. } => "OrchestratorProviderAdapterError",
        DispatchError::Attachment { .. } => "AttachmentClaimError",
        DispatchError::ProvidersManageRequired => "EnvironmentAuthorizationError",
        DispatchError::ProviderDisabled { .. } => "ThreadManagementProviderInstanceDisabledError",
        DispatchError::SubagentReadOnly { .. } => "OrchestratorSubagentThreadReadOnlyError",
        DispatchError::ThreadMoved { .. } => "OrchestratorThreadMovedError",
        DispatchError::AboveModeLimit { .. } => "OrchestratorThreadAboveModeLimitError",
        DispatchError::SelectionBusy { .. } => "OrchestratorProviderSelectionBusyError",
        DispatchError::SteerBlockedByQuestion { .. } => "OrchestratorSteerBlockedByQuestionError",
        DispatchError::AboveCeiling { .. } => "OrchestratorRuntimeModeAboveCeilingError",
        DispatchError::PreviouslyRejected { .. } => "OrchestratorCommandPreviouslyRejectedError",
        DispatchError::CommandIdConflict { .. } => "OrchestratorCommandIdConflictError",
    };
    named(name, error)
}

fn named(name: &str, error: &dyn std::error::Error) -> Value {
    let mut value = Map::new();
    value.insert("name".into(), name.into());
    value.insert("message".into(), error.to_string().into());
    if let Some(source) = error.source() {
        value.insert("cause".into(), source_defect(source));
    }
    Value::Object(value)
}

fn source_defect(error: &(dyn std::error::Error + 'static)) -> Value {
    // A shared cause is an error of its own around the one it shares.
    if let Some(shared) = error.downcast_ref::<Cause>() {
        return source_defect(shared.as_ref());
    }
    if let Some(error) = error.downcast_ref::<DispatchError>() {
        return dispatch_defect(error);
    }
    match error.downcast_ref::<ReadError>() {
        Some(ReadError::NotFound(thread_id)) => json!({
            "name": "ProjectionStoreThreadNotFoundError",
            "message": format!("No orchestration projection exists for thread {thread_id}."),
        }),
        _ => error.to_string().into(),
    }
}
