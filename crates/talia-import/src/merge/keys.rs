//! Whether the API keys of the other app come along with an import.
//!
//! SECURITY: a person sets it with "Also copy API keys" in the app, which is off
//! until then, and nothing that an agent can call does: the tool of the import
//! has no word for it. It counts for the one thread that the app starts for the
//! import, so no other agent gets it, whatever becomes of that thread. What is
//! asked before the import says it once more. It is kept in memory alone and
//! counts for one import.

use std::future::ready;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use serde_json::{Value, json};
use talia_app::{Registry, RpcError, RpcRequest};

const ALLOW: &str = "appImport.allowKeys";

/// The thread whose import may bring them. The newest word counts.
#[derive(Debug, Default)]
pub struct Allowed(Mutex<Option<String>>);

impl Allowed {
    fn thread(&self) -> MutexGuard<'_, Option<String>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    #[must_use]
    pub fn is_for(&self, thread: &str) -> bool {
        self.thread().as_deref() == Some(thread)
    }

    pub fn give(&self, thread: &str) {
        *self.thread() = Some(thread.to_owned());
    }

    /// After an import that failed: `thread` has it again, unless somebody gave it
    /// to another meanwhile.
    pub(super) fn give_back(&self, thread: &str) {
        self.thread().get_or_insert_with(|| thread.to_owned());
    }

    /// Whether `thread` had it. It has it no longer.
    pub(super) fn take(&self, thread: &str) -> bool {
        self.thread().take_if(|it| it == thread).is_some()
    }
}

/// `appImport.allowKeys`, talia's own: `{threadId, allow}` of the thread that the
/// app is about to start, where the person ticked it, or took that back.
pub(super) fn register(app: &mut Registry, allowed: Arc<Allowed>) {
    app.unary(ALLOW, move |request: RpcRequest| {
        let thread = request.payload.get("threadId").and_then(Value::as_str);
        let allow = request.payload.get("allow").and_then(Value::as_bool);
        ready(match (thread.filter(|thread| !thread.is_empty()), allow) {
            (Some(thread), Some(allow)) => {
                if allow {
                    allowed.give(thread);
                } else {
                    allowed.take(thread);
                }
                Ok(json!({ "threadId": thread, "allow": allow }))
            }
            _ => Err(RpcError::Die(format!(
                "{ALLOW} needs `threadId` and `allow`"
            ))),
        })
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_counts_once_and_for_one_thread() {
        let allowed = Allowed::default();
        assert!(!allowed.is_for("one") && !allowed.take("one"));
        allowed.give("one");
        assert!(allowed.is_for("one") && !allowed.is_for("two"));
        assert!(!allowed.take("two"));
        assert!(allowed.take("one"));
        assert!(!allowed.is_for("one") && !allowed.take("one"));
        allowed.give("one");
        allowed.give("two");
        assert!(!allowed.is_for("one") && allowed.is_for("two"));
        allowed.give_back("one");
        assert!(allowed.is_for("two"));
        assert!(allowed.take("two"));
        allowed.give_back("one");
        assert!(allowed.is_for("one"));
    }
}
