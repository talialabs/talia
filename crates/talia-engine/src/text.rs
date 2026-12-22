//! How a failed command is told: `UserFacingErrors.ts` and the error of
//! `dispatchCommand`.
//!
//! Upstream also replaces an SQLite error by advice, and a provider's missing
//! capability by a sentence. Those belong to the errors of `talia-store` and
//! `talia-rules`; here their own message is shown.

use std::error::Error;

use serde_json::{Map, Value, json};
use talia_contracts::CommandId;
use talia_kernel::{Cause, DispatchError, ReadError};
use talia_model::Command;
use talia_prims::js;

use crate::gate::NotAccepting;
use crate::policy;

const GENERIC_PREFIXES: [&str; 3] = [
    "Failed to dispatch orchestration V2 command",
    "Failed to dispatch orchestration command ",
    "Provider adapter failed while dispatching orchestration command ",
];

/// The most specific sentence of an error and its causes, or `None` when all of
/// them are generic (`userFacingDispatchErrorMessage`).
pub fn user_facing(error: &(dyn Error + 'static)) -> Option<String> {
    let mut told: Vec<String> = Vec::new();
    let mut next = Some(error);
    while let Some(error) = next {
        next = error.source();
        let text = error.to_string();
        let text = js::trim(&text);
        let generic = GENERIC_PREFIXES.iter().any(|p| text.starts_with(p));
        if !text.is_empty() && !generic && !told.iter().any(|earlier| earlier == text) {
            told.push(text.to_owned());
        }
    }
    told.pop()
}

/// What a handler refused, as upstream's decision fails: its `Rejected` exists
/// there only for commands with files. A refusal before the locks keeps it.
pub fn as_upstream(command: &Command, error: DispatchError) -> DispatchError {
    match error {
        DispatchError::Rejected {
            command_id,
            command_type,
            cause,
        } if !policy::may_have_claimed_files(command) => DispatchError::Dispatch {
            command_id,
            command_type,
            cause,
        },
        error => error,
    }
}

/// `OrchestrationV2DispatchCommandError`, encoded.
pub fn wire(command_id: &CommandId, command_type: &str, error: &(dyn Error + 'static)) -> Value {
    let detail = user_facing(error);
    let mut wire = Map::new();
    wire.insert("_tag".into(), json!("OrchestrationV2DispatchCommandError"));
    wire.insert("commandId".into(), json!(command_id));
    wire.insert("commandType".into(), json!(command_type));
    let message = detail.as_deref().unwrap_or(GENERIC_PREFIXES[0]);
    wire.insert("message".into(), json!(message));
    if let Some(detail) = &detail {
        wire.insert("detail".into(), json!(detail));
    }
    wire.insert("cause".into(), defect(error));
    Value::Object(wire)
}

/// `Schema.Defect`: an error as `{ name, message, cause? }`, a plain reason as
/// its text.
fn defect(error: &(dyn Error + 'static)) -> Value {
    let message = error.to_string();
    // An error made from a string: its `Debug` is the string's.
    if error.source().is_none() && format!("{error:?}") == format!("{message:?}") {
        return Value::String(message);
    }
    let mut defect = Map::new();
    defect.insert("name".into(), json!(name(error)));
    defect.insert("message".into(), json!(message));
    if let Some(cause) = error.source() {
        defect.insert("cause".into(), self::defect(cause));
    }
    Value::Object(defect)
}

/// Upstream's class, for the errors that have one here.
fn name(error: &(dyn Error + 'static)) -> &'static str {
    // A shared cause is an error of its own around the one it shares.
    if let Some(shared) = error.downcast_ref::<Cause>() {
        return name(shared.as_ref());
    }
    if error.is::<NotAccepting>() {
        return "ServerRuntimeStartupError";
    }
    if let Some(ReadError::NotFound(_)) = error.downcast_ref() {
        return "ProjectionStoreThreadNotFoundError";
    }
    let Some(error) = error.downcast_ref::<DispatchError>() else {
        return "Error";
    };
    match error {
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
    }
}

/// The message with its causes, for the log and the outbox.
pub fn chain(error: &(dyn Error + 'static)) -> String {
    let mut text = error.to_string();
    let mut next = error.source();
    while let Some(cause) = next {
        let words = cause.to_string();
        // An error that shows its cause already says it.
        if !text.ends_with(&words) {
            text.push_str(": ");
            text.push_str(&words);
        }
        next = cause.source();
    }
    text
}
