//! The form upstream stores a value in, where it differs from the one it sends.
//!
//! A `Schema.optional` key may hold `undefined`. Upstream's JSON codec, which
//! writes the wire, turns that into `null`; `JSON.stringify`, which writes
//! event payloads and projection rows, leaves the key out:
//!
//! ```json
//! { "id": "subagent:1", "modelSelection": null }
//! { "id": "subagent:1" }
//! ```
//!
//! A field where `null` cannot be a value of its own holds `undefined` as
//! `Some(None)`, and [`skip_undefined`] drops it while the stored form is being
//! written. Where `null` is a value (`optional(NullOr(X))`, untyped values),
//! `Some(None)` is `null` in both forms: the type cannot say the value was
//! `undefined`, and a writer that must leave such a key out does so itself.
//!
//! [`to_value`] and [`with`] write the stored form. Reading is the same for
//! both.

use std::cell::Cell;

use serde::Serialize;
use serde_json::Value;

thread_local! {
    /// Set while this thread is writing the stored form. A `skip_serializing_if`
    /// function takes no other argument.
    static STORING: Cell<bool> = const { Cell::new(false) };
}

/// Sets the flag until dropped, so that an early return or a panic restores it.
struct StoredForm {
    was_storing: bool,
}

impl StoredForm {
    fn enter() -> Self {
        Self {
            was_storing: STORING.replace(true),
        }
    }
}

impl Drop for StoredForm {
    fn drop(&mut self) {
        STORING.set(self.was_storing);
    }
}

/// `serde_json::to_value` in the stored form.
///
/// # Errors
///
/// When the value fails to serialize.
pub fn to_value<T: Serialize + ?Sized>(value: &T) -> Result<Value, serde_json::Error> {
    with(|| serde_json::to_value(value))
}

/// Runs `write`, in which this thread serializes the stored form.
pub fn with<T>(write: impl FnOnce() -> T) -> T {
    let _form = StoredForm::enter();
    write()
}

/// `skip_serializing_if` for a key whose `Some(None)` is `undefined`.
pub fn skip_undefined<T>(value: &Option<Option<T>>) -> bool {
    match value {
        None => true,
        Some(None) => STORING.get(),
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
