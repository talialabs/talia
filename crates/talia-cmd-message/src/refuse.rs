//! Errors and optional fields, as every module here needs them.

use std::error::Error;

use talia_kernel::{Decide, DispatchError, HandoffError, ReadError, cause};
use talia_model::*;

/// The value of a field that may be absent or `undefined`.
pub(crate) fn value<T>(field: &Option<Option<T>>) -> Option<&T> {
    field.as_ref().and_then(Option::as_ref)
}

/// `...(x === undefined ? {} : { x })`: the field is left out without a value.
pub(crate) fn optional<T: Clone>(field: &Option<Option<T>>) -> Option<Option<T>> {
    value(field).cloned().map(Some)
}

/// Upstream's `OrchestratorDispatchError`, with a sentence or an error as its
/// cause (`mapDispatchError`).
pub(crate) fn failed(
    cx: &Decide<'_>,
    command: &Command,
    why: impl Into<Box<dyn Error + Send + Sync>>,
) -> DispatchError {
    cx.fail(command, cause(why))
}

/// A case upstream handles and this server does not.
pub(crate) fn unbuilt(cx: &Decide<'_>, command: &Command, what: &str) -> DispatchError {
    cx.reject(
        command,
        format!("{what} is not available on this server yet"),
    )
}

/// Upstream's `OrchestratorProjectionError`.
pub(crate) fn projection(thread_id: &ThreadId, error: ReadError) -> DispatchError {
    DispatchError::Projection {
        thread_id: thread_id.clone(),
        cause: Some(cause(error)),
    }
}

/// What stands in the way of telling another agent the conversation.
pub(crate) fn handing_over(
    cx: &Decide<'_>,
    command: &Command,
    error: HandoffError,
) -> DispatchError {
    match error {
        HandoffError::Read(error) => projection(command.thread_id(), error),
        HandoffError::Refused(cause) => cx.fail(command, cause),
    }
}
