//! What a failed start stores and shows (`makeProviderFailure` and
//! `curatedCauseMessages`, `provider-core/src/server/failure.ts`).

use std::error::Error;

use serde_json::Value;
use talia_contracts::OrchestrationV2ProviderFailureClass;
use talia_model::*;
use talia_provider::failure::{FailureInput, known_message, provider_failure};

pub(crate) use talia_contracts::OrchestrationV2ProviderFailureClass as Class;

/// Whether Codex failed over what its native session holds: a history it cannot
/// decrypt, or a recording that is too long. Every later turn there fails too
/// (`classifyCodexManagedError`, `isCodexRejectedAudioInput`).
pub(crate) fn rejects_history(failure: &ProviderFailure) -> bool {
    const ENCRYPTED: &str = "invalid_encrypted_content";
    let code = failure.code.as_ref().map(|code| code.as_str());
    let message = failure.message.as_str();
    // Older records hold the answer of the service as it came.
    let answer = unwrapped(&Value::String(message.to_owned()));
    let names = |value: &Value| {
        let error = unwrapped(value);
        error.get("code").unwrap_or(&error).as_str() == Some(ENCRYPTED)
    };
    let details = ["message", "additionalDetails"];
    code == Some(ENCRYPTED)
        || names(&answer)
        || details
            .iter()
            .any(|key| answer.get(*key).is_some_and(names))
        || (code == Some("badRequest") && message.contains("The audio input is too long"))
        || message.contains(".audio_url': string too long")
}

fn unwrapped(value: &Value) -> Value {
    let parsed = value.as_str().map(serde_json::from_str::<Value>);
    let value = match parsed {
        Some(Ok(parsed)) => parsed,
        _ => value.clone(),
    };
    value.get("error").cloned().unwrap_or(value)
}

/// `startFailureMessage`: what was written for the user, else the cause's
/// message, else its own.
pub(crate) fn start_message(error: &(dyn Error + 'static)) -> String {
    known_message(error).unwrap_or_else(|| error.source().unwrap_or(error).to_string())
}

/// A failure with a message that is already for the user, made safe to store.
pub(crate) fn failure(
    class: OrchestrationV2ProviderFailureClass,
    message: &str,
    code: Option<&str>,
) -> ProviderFailure {
    provider_failure(FailureInput {
        message: Some(message),
        code,
        class: Some(class),
        ..FailureInput::default()
    })
}
