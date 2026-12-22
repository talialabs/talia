//! `ThreadHandoffError`: why a move did not start or did not finish. The
//! message is shown to the user and kept on the thread.

use serde_json::Value;
use talia_app::RpcError;
use talia_contracts_rpc::ThreadHandoffErrorReason as Reason;
use talia_kernel::{AgentToolFailure, DispatchError, ReadError};

#[derive(Clone, Debug, thiserror::Error)]
#[error("{message}")]
pub(crate) struct Refusal {
    pub reason: Reason,
    pub message: String,
    cause: Option<Value>,
}

impl Refusal {
    fn new(reason: Reason, message: impl Into<String>) -> Self {
        Self {
            reason,
            message: message.into(),
            cause: None,
        }
    }

    pub fn not_found(message: impl Into<String>) -> Self {
        Self::new(Reason::NotFound, message)
    }

    pub fn refused(message: impl Into<String>) -> Self {
        Self::new(Reason::Refused, message)
    }

    pub fn failed(message: impl Into<String>) -> Self {
        Self::new(Reason::Failed, message)
    }

    pub fn project_required(message: impl Into<String>) -> Self {
        Self::new(Reason::ProjectRequired, message)
    }

    /// A thread that could not be read, with the cause as upstream nests it
    /// when there is none.
    pub fn no_thread(thread_id: &str, error: &ReadError) -> Self {
        let cause = match error {
            ReadError::NotFound(_) => serde_json::json!({
                "name": "OrchestratorProjectionError",
                "message": format!("Failed to load orchestration projection for thread {thread_id}."),
                "cause": {
                    "name": "ProjectionStoreThreadNotFoundError",
                    "message": format!("No orchestration projection exists for thread {thread_id}."),
                },
            }),
            other => Value::String(other.to_string()),
        };
        Self {
            cause: Some(cause),
            ..Self::not_found("The thread was not found.")
        }
    }

    pub fn because(mut self, cause: Value) -> Self {
        self.cause = Some(cause);
        self
    }

    /// A command this crate dispatched was not taken.
    pub fn dispatch(error: &DispatchError) -> Self {
        Self::refused(error.to_string())
    }

    pub fn rpc(&self) -> RpcError {
        let mut error = serde_json::json!({
            "_tag": "ThreadHandoffError",
            "reason": self.reason.as_str(),
            "message": self.message,
        });
        if let Some(cause) = &self.cause {
            error["cause"] = cause.clone();
        }
        RpcError::Fail(error)
    }

    /// What an agent that asked to move its thread is told.
    pub fn agent(&self) -> AgentToolFailure {
        let code = match self.reason {
            Reason::NotFound => "thread_not_found",
            Reason::Refused => "invalid_request",
            Reason::Failed | Reason::ProjectRequired => "orchestration_error",
        };
        AgentToolFailure {
            code,
            message: self.message.clone(),
        }
    }
}
