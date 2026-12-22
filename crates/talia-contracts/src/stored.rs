//! The form upstream stores a value in, where it differs from the one it sends,
//! and what a stored text says beyond the value upstream reads from it.
//!
//! # Writing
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
//! [`to_value`] and [`with`] write the stored form.
//!
//! # Keys that were never set
//!
//! Upstream's encoder writes the keys the value in memory has. Some keys with a
//! decoding default are optional in the writer's type, so a record built from
//! scratch can lack them, while one that has been through the decoder holds
//! their defaults and is written with them. Such a field is a [`Defaulted`].
//!
//! Reading fills the default and marks it set, as upstream's decoder does, so
//! code that reads a record and writes it again matches upstream without doing
//! anything. Inside [`as_written`] an absent key stays unset, so that a stored
//! text comes out again unchanged.

use std::cell::Cell;
use std::ops::{Deref, DerefMut};
use std::thread::LocalKey;

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;

type Flag = LocalKey<Cell<bool>>;

thread_local! {
    /// Set while this thread is writing the stored form. A `skip_serializing_if`
    /// function takes no other argument.
    static STORING: Cell<bool> = const { Cell::new(false) };
    /// Set while this thread reads absent keys as unset, for the same reason: a
    /// `default` function takes no argument.
    static AS_WRITTEN: Cell<bool> = const { Cell::new(false) };
}

/// Sets a flag until dropped, so that an early return or a panic restores it.
struct Raised {
    flag: &'static Flag,
    before: bool,
}

impl Raised {
    fn new(flag: &'static Flag) -> Self {
        Self {
            flag,
            before: flag.replace(true),
        }
    }
}

impl Drop for Raised {
    fn drop(&mut self) {
        self.flag.set(self.before);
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
    let _raised = Raised::new(&STORING);
    write()
}

/// Runs `read`, in which this thread deserializes a key that a writer may
/// leave unset as unset when the text lacks it. The value is still the default.
pub fn as_written<T>(read: impl FnOnce() -> T) -> T {
    let _raised = Raised::new(&AS_WRITTEN);
    read()
}

/// The value of a key with a decoding default that its writer may leave unset
/// (`Schema.optional(X).pipe(withDecodingDefault(..))`).
///
/// It reads as the `T` it holds, the default when nothing was set. It is written
/// only when it is set: built with [`new`](Self::new) or `into`, borrowed
/// mutably, or read by upstream's rules. [`Default`] is the unset state.
///
/// ```
/// use talia_contracts::Defaulted;
///
/// let mut tasks: Defaulted<Vec<u8>> = Defaulted::default();
/// assert!(tasks.is_empty() && tasks.is_unset());
/// tasks.clear(); // upstream's `tasks: []`
/// assert!(!tasks.is_unset());
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Defaulted<T> {
    value: T,
    set: bool,
}

impl<T> Defaulted<T> {
    /// A value that was set, and so is written.
    #[must_use]
    pub const fn new(value: T) -> Self {
        Self { value, set: true }
    }

    /// Whether writing leaves the key out.
    #[must_use]
    pub const fn is_unset(&self) -> bool {
        !self.set
    }

    #[must_use]
    pub fn into_inner(self) -> T {
        self.value
    }

    /// What reading an absent key gives.
    #[doc(hidden)]
    #[must_use]
    pub fn absent(default: T) -> Self {
        Self {
            value: default,
            set: !AS_WRITTEN.get(),
        }
    }
}

impl<T> Deref for Defaulted<T> {
    type Target = T;

    fn deref(&self) -> &T {
        &self.value
    }
}

/// Changing a value sets it, as assigning the key does upstream.
impl<T> DerefMut for Defaulted<T> {
    fn deref_mut(&mut self) -> &mut T {
        self.set = true;
        &mut self.value
    }
}

impl<T> From<T> for Defaulted<T> {
    fn from(value: T) -> Self {
        Self::new(value)
    }
}

impl<T> FromIterator<T> for Defaulted<Vec<T>> {
    fn from_iter<I: IntoIterator<Item = T>>(elements: I) -> Self {
        Self::new(elements.into_iter().collect())
    }
}

impl<'a, T> IntoIterator for &'a Defaulted<Vec<T>> {
    type Item = &'a T;
    type IntoIter = std::slice::Iter<'a, T>;

    fn into_iter(self) -> Self::IntoIter {
        self.value.iter()
    }
}

impl<'a, T> IntoIterator for &'a mut Defaulted<Vec<T>> {
    type Item = &'a mut T;
    type IntoIter = std::slice::IterMut<'a, T>;

    fn into_iter(self) -> Self::IntoIter {
        self.set = true;
        self.value.iter_mut()
    }
}

/// The value alone. The field leaves an unset key out with
/// [`Defaulted::is_unset`].
impl<T: Serialize> Serialize for Defaulted<T> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.value.serialize(serializer)
    }
}

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Defaulted<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        T::deserialize(deserializer).map(Self::new)
    }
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

    #[test]
    fn a_key_that_was_never_set_is_not_written() {
        let read = |text: &serde_json::Value| {
            let mut thread = serde_json::from_value::<Keys>(text.clone()).unwrap();
            let written = serde_json::to_value(&thread).unwrap();
            thread.list.clear();
            (written, serde_json::to_value(&thread).unwrap())
        };
        // Upstream's decoder fills the default, which is then written.
        assert_eq!(read(&json!({})).0, json!({"list": [], "goal": null}));
        // As written, a key stays away until something sets it.
        let (written, cleared) = super::as_written(|| read(&json!({})));
        assert_eq!(written, json!({}));
        assert_eq!(cleared, json!({"list": []}));
    }

    /// Two fields as the generator declares them.
    #[derive(serde::Serialize, serde::Deserialize)]
    struct Keys {
        #[serde(default = "absent", skip_serializing_if = "super::Defaulted::is_unset")]
        list: super::Defaulted<Vec<u8>>,
        #[serde(default = "absent", skip_serializing_if = "super::Defaulted::is_unset")]
        goal: super::Defaulted<Option<u8>>,
    }

    fn absent<T: Default>() -> super::Defaulted<T> {
        super::Defaulted::absent(T::default())
    }
}
