//! The form upstream stores a value in, as opposed to the form it sends.
//!
//! Upstream sends a value through its JSON codec, which writes a key whose
//! value is `undefined` as `null`. It stores a value (an event's payload, a
//! projection row's `payload_json`) with `JSON.stringify` over the schema's
//! encoded form, which leaves such a key out. So one in-memory value has two
//! JSON forms:
//!
//! ```json
//! { "id": "subagent:1", "modelSelection": null }   // sent
//! { "id": "subagent:1" }                           // stored
//! ```
//!
//! The difference is only visible on `Schema.optional(X)` fields where `null`
//! is not a value of `X`: there `Some(None)` can only stand for `undefined`.
//! Where `null` is a value of the field (`optional(NullOr(X))`, or an untyped
//! value), `Some(None)` is written as `null` in both forms, and the type cannot
//! say that the value was `undefined`. The daily-use key has such cases
//! (`lastSnoozeWakeAt` on `thread.pinned`, `limitRecovery` on
//! `thread.settled`); there the writer names the keys and the core's sink
//! stores the event without them (`talia-core`, `CommitCommand`).
//!
//! [`to_value`] and [`with`] serialise in the stored form. Reading needs
//! nothing special: both forms decode to a value upstream treats the same.

use std::cell::Cell;

use serde::Serialize;
use serde_json::Value;

thread_local! {
    static STORED: Cell<bool> = const { Cell::new(false) };
}

/// Turns the stored form on for the current thread until dropped.
struct StoredForm {
    previous: bool,
}

impl StoredForm {
    fn enter() -> Self {
        Self {
            previous: STORED.with(|stored| stored.replace(true)),
        }
    }
}

impl Drop for StoredForm {
    fn drop(&mut self) {
        STORED.with(|stored| stored.set(self.previous));
    }
}

/// The value as upstream stores it.
pub fn to_value<T: Serialize + ?Sized>(value: &T) -> Result<Value, serde_json::Error> {
    let _form = StoredForm::enter();
    serde_json::to_value(value)
}

/// Runs `write` with the stored form on, for writing with another serializer:
/// `stored::with(|| talia_json::to_string(&event))`.
///
/// The form is a property of the current thread, so `write` must serialise on
/// the thread that calls it.
pub fn with<T>(write: impl FnOnce() -> T) -> T {
    let _form = StoredForm::enter();
    write()
}

/// `skip_serializing_if` for a field that can be `undefined` but not `null`.
///
/// Absent is always skipped. `Some(None)` is `undefined`: written as `null`
/// when sending, left out when storing.
#[doc(hidden)]
pub fn skip_undefined<T>(value: &Option<Option<T>>) -> bool {
    match value {
        None => true,
        Some(None) => STORED.with(Cell::get),
        Some(Some(_)) => false,
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use crate::OrchestrationV2Subagent;

    fn subagent(model_selection: serde_json::Value) -> serde_json::Value {
        json!({
            "id": "node:1",
            "threadId": "thread:1",
            "runId": "run:1",
            "parentNodeId": "node:0",
            "origin": "provider_native",
            "createdBy": "agent",
            "driver": "codex",
            "providerInstanceId": "codex",
            "providerThreadId": null,
            "childThreadId": null,
            "nativeTaskRef": null,
            "prompt": "hello",
            "title": null,
            "model": null,
            "modelSelection": model_selection,
            "status": "running",
            "result": null,
            "startedAt": null,
            "completedAt": null,
            "updatedAt": "2026-01-01T00:00:00.000Z"
        })
    }

    #[test]
    fn undefined_is_null_when_sent_and_absent_when_stored() {
        let wire = subagent(serde_json::Value::Null);
        let decoded: OrchestrationV2Subagent = match serde_json::from_value(wire.clone()) {
            Ok(decoded) => decoded,
            Err(error) => panic!("the subagent does not decode: {error}"),
        };
        assert_eq!(decoded.model_selection, Some(None));
        assert_eq!(serde_json::to_value(&decoded).unwrap(), wire);

        let stored = super::to_value(&decoded).unwrap();
        assert!(stored.get("modelSelection").is_none());
        assert_eq!(stored["providerThreadId"], serde_json::Value::Null);
        // The flag does not outlive the call.
        assert_eq!(serde_json::to_value(&decoded).unwrap(), wire);

        let text = super::with(|| serde_json::to_string(&decoded)).unwrap();
        assert!(!text.contains("modelSelection"));
    }
}
