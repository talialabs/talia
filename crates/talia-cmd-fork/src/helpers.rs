//! Small things every handler here does.

use talia_kernel::{Decide, DispatchError, ReadError, cause};
use talia_model::{Command, Thread, ThreadId};
use talia_rules as rules;

/// The value of a field that may be absent or `undefined`.
pub(crate) fn value<T>(field: &Option<Option<T>>) -> Option<&T> {
    field.as_ref().and_then(Option::as_ref)
}

/// Upstream's `OrchestratorDispatchError` with a sentence as its cause.
pub(crate) fn refuse(cx: &Decide<'_>, command: &Command, why: impl Into<String>) -> DispatchError {
    cx.fail(command, cause(why.into()))
}

/// A command that is not this crate's.
pub(crate) fn unbuilt(cx: &Decide<'_>, command: &Command) -> DispatchError {
    let kind = command.kind();
    refuse(
        cx,
        command,
        format!("{kind} is not available on this server yet"),
    )
}

/// Upstream's `OrchestratorProjectionError`.
pub(crate) fn projection(thread_id: &ThreadId, error: ReadError) -> DispatchError {
    DispatchError::Projection {
        thread_id: thread_id.clone(),
        cause: Some(cause(error)),
    }
}

/// The source's modes go to the new run, so its caller must be allowed them
/// (`refuseAboveDispatchModeLimit`).
pub(crate) fn refuse_above_limit(
    cx: &Decide<'_>,
    command: &Command,
    thread: &Thread,
) -> Result<(), DispatchError> {
    let modes = (thread.runtime_mode, thread.interaction_mode);
    let exceeded = cx
        .mode_limit
        .and_then(|limit| rules::exceeded_mode(limit, modes));
    match exceeded {
        None => Ok(()),
        Some(mode) => Err(DispatchError::AboveModeLimit {
            command_id: command.command_id().clone(),
            thread_id: thread.id.clone(),
            mode,
            runtime_mode: modes.0,
            interaction_mode: modes.1,
        }),
    }
}
