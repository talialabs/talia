//! Small things every handler here does.

use talia_kernel::{Decide, DispatchError, ReadError, cause};
use talia_model::{Command, Thread, ThreadId, Timestamp};

/// The value of a field that may be absent or `null`, which JavaScript's
/// `== null` does not tell apart.
pub(crate) fn value<T>(field: &Option<Option<T>>) -> Option<&T> {
    field.as_ref().and_then(Option::as_ref)
}

/// Upstream's `OrchestratorDispatchError` with a sentence as its cause.
pub(crate) fn refuse(cx: &Decide<'_>, command: &Command, why: impl Into<String>) -> DispatchError {
    cx.fail(command, cause(why.into()))
}

/// The plain error of a case this server does not handle.
pub(crate) fn unbuilt(cx: &Decide<'_>, command: &Command) -> DispatchError {
    unbuilt_what(cx, command, command.kind())
}

pub(crate) fn unbuilt_what(cx: &Decide<'_>, command: &Command, what: &str) -> DispatchError {
    refuse(
        cx,
        command,
        format!("{what} is not available on this server yet"),
    )
}

/// Upstream's `findThread`: deleted threads are found, they keep their id.
pub(crate) async fn find_thread(
    cx: &Decide<'_>,
    thread_id: &ThreadId,
) -> Result<Option<Thread>, DispatchError> {
    let found = cx.reads.find_thread(thread_id).await;
    found.map_err(|error| DispatchError::Projection {
        thread_id: thread_id.clone(),
        cause: Some(cause(error)),
    })
}

/// Upstream's `projectionStore.getThread`: the thread must be stored.
pub(crate) async fn load_thread(
    cx: &Decide<'_>,
    thread_id: &ThreadId,
) -> Result<Thread, DispatchError> {
    let found = find_thread(cx, thread_id).await?;
    found.ok_or_else(|| DispatchError::Projection {
        thread_id: thread_id.clone(),
        cause: Some(cause(ReadError::NotFound(thread_id.clone()))),
    })
}

/// Upstream's `DateTime.make` of a string a client sent.
pub(crate) fn parse_time(text: &str) -> Option<Timestamp> {
    let parsed = talia_prims::DateTimeUtc::parse(text)?;
    Timestamp::from_epoch_millis(parsed.millis())
}
