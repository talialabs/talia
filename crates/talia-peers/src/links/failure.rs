use serde_json::{Value, json};
use talia_app::RpcError;
pub(crate) use talia_contracts_rpc::PeerLinkErrorReason as Reason;

/// `PeerLinkError`: why linking or calling failed, in words for the user.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{message}")]
pub struct Failure {
    pub reason: Reason,
    pub message: String,
    /// Who answered at the address of the environment the user picked.
    pub answered_as: Option<String>,
}

impl Failure {
    pub(crate) fn new(reason: Reason, message: impl Into<String>) -> Self {
        Self {
            reason,
            message: message.into(),
            answered_as: None,
        }
    }

    pub(crate) fn storage(cause: impl std::fmt::Display) -> Self {
        tracing::warn!(%cause, "Peer link storage failed");
        Self::new(
            Reason::Storage,
            "Linked environments could not be read or saved here. The server log has details.",
        )
    }

    pub(crate) fn encoded(&self) -> Value {
        let mut value = json!({
            "_tag": "PeerLinkError", "reason": self.reason, "message": self.message,
        });
        if let Some(answered_as) = &self.answered_as {
            value["answeredAs"] = answered_as.as_str().into();
        }
        value
    }
}

impl From<talia_store::Error> for Failure {
    fn from(error: talia_store::Error) -> Self {
        Self::storage(error)
    }
}

impl From<Failure> for RpcError {
    fn from(failure: Failure) -> Self {
        Self::Fail(failure.encoded())
    }
}
