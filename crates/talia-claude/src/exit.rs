//! Why a CLI ended, in upstream's words (`ClaudeAdapter.ts:884-1008`,
//! `2045-2080`).

use std::sync::Arc;

use serde_json::Value;
use talia_claude_cli::{Error, Message};
use talia_claude_events::ProcessFailure;

const ROOT_REFUSAL: &str =
    "--dangerously-skip-permissions cannot be used with root/sudo privileges for security reasons";
const NOT_FOUND: &str = "No conversation found with session ID:";

/// The failed run of a CLI. Its message is what the user sees, where it is
/// about the start.
#[derive(Clone, Debug, thiserror::Error)]
pub enum Exit {
    #[error("Claude Code exited before it started: {ROOT_REFUSAL}")]
    RootRefusal,
    #[error(
        "Claude Code could not find this conversation to resume. Send the message again to continue in a new Claude session with this thread's history."
    )]
    ConversationNotFound,
    #[error("{status} before it started. {guidance}")]
    Startup {
        status: String,
        guidance: &'static str,
    },
    #[error(transparent)]
    Other(Arc<Error>),
}

/// Whether this result says that the session to resume does not exist.
pub fn is_conversation_not_found(message: &Message) -> bool {
    let raw = &message.raw;
    raw.get("type").and_then(Value::as_str) == Some("result")
        && raw.get("subtype").and_then(Value::as_str) != Some("success")
        && raw
            .get("errors")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .any(|error| error.starts_with(NOT_FOUND))
}

/// The SDK's `telemetryMessage` and `errorClass`, for the exits it classifies.
fn process_exit(error: &Error) -> Option<(String, &'static str)> {
    let Error::Exited { status, .. } = error else {
        return None;
    };
    let code = match (status.code, status.signal) {
        (Some(_), _) => "process_exited_nonzero",
        (None, Some(_)) => "process_killed_by_signal",
        (None, None) => return None,
    };
    Some((status.describe(), code))
}

/// `providerProcessExitGuidance`.
fn guidance(stderr: &str) -> &'static str {
    let word = |ch: Option<char>| ch.is_some_and(|ch| ch.is_ascii_alphanumeric() || ch == '_');
    let eperm = stderr.match_indices("EPERM").any(|(at, found)| {
        !word(stderr[..at].chars().next_back()) && !word(stderr[at + found.len()..].chars().next())
    });
    if eperm || stderr.contains("Operation not permitted") {
        "It was denied access to a file or folder (EPERM). On macOS, allow T3 Code under System Settings > Privacy & Security > Files and Folders, or move the project out of Desktop, Documents, or Downloads, then retry the turn."
    } else {
        "Check the server logs for the provider's output, then retry the turn."
    }
}

impl Exit {
    /// `answered`: the CLI had said anything. `missing`: it had said that the
    /// conversation does not exist.
    pub fn new(error: Error, answered: bool, missing: bool, stderr: &str) -> Self {
        if !answered && stderr.contains(ROOT_REFUSAL) {
            return Self::RootRefusal;
        }
        if missing || (!answered && stderr.contains(NOT_FOUND)) {
            return Self::ConversationNotFound;
        }
        match process_exit(&error) {
            Some((status, _)) if !answered => {
                // The turn's failure leaves this output out, so the log is the
                // only place that keeps it.
                tracing::warn!(%status, %stderr, "Claude Code exited before it started");
                Self::Startup {
                    status,
                    guidance: guidance(stderr),
                }
            }
            _ => Self::Other(Arc::new(error)),
        }
    }

    pub fn failure(&self) -> ProcessFailure {
        match self {
            Self::Other(error) => {
                let (status, code) = process_exit(error).unzip();
                ProcessFailure {
                    status,
                    known_message: None,
                    code: code.map(str::to_owned),
                }
            }
            known => ProcessFailure {
                status: None,
                known_message: Some(known.to_string()),
                code: None,
            },
        }
    }
}
