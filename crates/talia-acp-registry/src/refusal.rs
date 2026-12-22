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
}

impl Refusal {
    #[must_use]
    pub fn new(reason: Reason, message: impl Into<String>) -> Self {
        Self {
            reason,
            message: message.into(),
            cause: None,
        }
    }

    #[must_use]
    pub fn because(mut self, name: &'static str, message: impl Into<String>) -> Self {
        self.cause = Some((name, message.into()));
        self
    }

    /// The `AcpRegistryOperationError` on the wire.
    #[must_use]
    pub fn wire(&self) -> Value {
        let mut own = json!({"name": "AcpRegistryError", "message": self.message});
        if let Some((name, message)) = &self.cause {
            own["cause"] = json!({"name": name, "message": message});
        }
        json!({
            "_tag": "AcpRegistryOperationError",
            "reason": self.reason,
            "message": self.message,
            "cause": own,
        })
    }
}
