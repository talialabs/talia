//! Why a call about the registry is refused, as the web app is told
//! (`AcpRegistryError` and `toAcpRegistryOperationError`).

use serde_json::{Value, json};
use talia_contracts_rpc::AcpRegistryOperationErrorReason as Reason;

#[derive(Debug, Clone, thiserror::Error)]
#[error("{message}")]
pub struct Refusal {
    pub reason: Reason,
    pub message: String,
    /// What made it so, by name and words, where upstream's can be told.
    cause: Option<(&'static str, String)>,
    /// Upstream makes this one itself rather than from an `AcpRegistryError`.
    own: bool,
    /// The thread that holds a session whose history could not be copied.
    thread: Option<String>,
}

impl Refusal {
    #[must_use]
    pub fn new(reason: Reason, message: impl Into<String>) -> Self {
        Self {
            reason,
            message: message.into(),
            cause: None,
            own: false,
            thread: None,
        }
    }

    /// A refusal that carries no `AcpRegistryError`, only what caused it.
    #[must_use]
    pub fn bare(reason: Reason, message: impl Into<String>) -> Self {
        Self {
            own: true,
            ..Self::new(reason, message)
        }
    }

    #[must_use]
    pub fn about(mut self, thread: impl Into<String>) -> Self {
        self.thread = Some(thread.into());
        self
    }

    #[must_use]
    pub fn because(mut self, name: &'static str, message: impl Into<String>) -> Self {
        self.cause = Some((name, message.into()));
        self
    }

    /// The `AcpRegistryOperationError` on the wire.
    #[must_use]
    pub fn wire(&self) -> Value {
        let mut wire = json!({
            "_tag": "AcpRegistryOperationError",
            "reason": self.reason,
            "message": self.message,
        });
        if let Some(thread) = &self.thread {
            wire["threadId"] = json!(thread);
        }
        let cause = self
            .cause
            .as_ref()
            .map(|(name, message)| json!({"name": name, "message": message}));
        let cause = match (self.own, cause) {
            (true, cause) => cause,
            (false, deeper) => {
                let mut own = json!({"name": "AcpRegistryError", "message": self.message});
                if let Some(deeper) = deeper {
                    own["cause"] = deeper;
                }
                Some(own)
            }
        };
        if let Some(cause) = cause {
            wire["cause"] = cause;
        }
        wire
    }
}
