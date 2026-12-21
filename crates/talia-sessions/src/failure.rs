//! What a thread shows when its agent process died: `makeProviderFailure({ cause })`
//! of `provider-core/src/server/failure.ts`, for the errors of [`AdapterError`].
//!
//! Upstream also recognises errors of single adapters by their tag
//! (`ClaudeCodeStartupExitError` and others) and shows their text. Those types
//! are not visible from here.

use std::error::Error;

use talia_provider::AdapterError;

type Cause = std::sync::Arc<dyn Error + Send + Sync>;

const DEFAULT: &str = "Provider turn failed.";

struct Category {
    summary: &'static str,
    guidance: &'static str,
}

const CHECK_LOGS: &str = "Retry the turn; if it keeps failing, check the provider and server logs.";

fn category(error: &AdapterError) -> Option<Category> {
    let (summary, guidance) = match error {
        AdapterError::TurnStart { .. } => (
            "The provider could not start this turn",
            "Retry the turn; if it keeps failing, check the provider setup and server logs.",
        ),
        AdapterError::EventStream { .. } => {
            ("The provider event stream closed unexpectedly", CHECK_LOGS)
        }
        AdapterError::OpenSession { .. } => (
            "The provider session could not be opened",
            "Check that the provider is installed and signed in, then retry the turn.",
        ),
        AdapterError::ResumeThread { .. } => {
            ("The provider conversation could not be resumed", CHECK_LOGS)
        }
        _ => return None,
    };
    Some(Category { summary, guidance })
}

/// A shared cause is an error itself, so it hides the type of what it holds.
fn unshared<'a>(mut error: &'a (dyn Error + 'static)) -> &'a (dyn Error + 'static) {
    while let Some(shared) = error.downcast_ref::<Cause>() {
        error = &**shared;
    }
    error
}

/// The message of the innermost known wrapper, or of an error that is safe to show.
pub fn failure_message(error: &AdapterError) -> String {
    let mut found: Option<Category> = None;
    let mut reason = None;
    let mut next: Option<&(dyn Error + 'static)> = Some(error);
    for _ in 0..16 {
        let Some(error) = next.map(unshared) else {
            break;
        };
        if let Some(known) = error.downcast_ref::<AdapterError>() {
            match known {
                AdapterError::ThreadInUse { .. } | AdapterError::CompactionUnsupported { .. } => {
                    return known.to_string();
                }
                AdapterError::Protocol {
                    reason: Some(typed),
                    ..
                } if found.is_some() => {
                    reason = reason.or(match *typed {
                        "previous_turn_active" => Some("the previous turn is still running"),
                        "attachment_unreadable" => Some("an attachment could not be read"),
                        _ => None,
                    });
                }
                _ => {}
            }
            if let Some(category) = category(known) {
                found = Some(category);
                reason = None;
            }
        }
        next = error.source();
    }
    match (found, reason) {
        (None, _) => DEFAULT.to_owned(),
        (Some(c), Some(reason)) => format!("{}: {reason}. {}", c.summary, c.guidance),
        (Some(c), None) => format!("{}. {}", c.summary, c.guidance),
    }
}
