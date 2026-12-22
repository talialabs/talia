//! What can go wrong with an agent: `effect-acp/src/errors.ts`.

use serde_json::Value;

pub const AUTH_REQUIRED: i64 = -32000;
pub const METHOD_NOT_FOUND: i64 = -32601;
pub const INVALID_PARAMS: i64 = -32602;
pub const INTERNAL_ERROR: i64 = -32603;

#[derive(Debug, Clone, thiserror::Error)]
pub enum AcpError {
    /// The agent answered with an error, or the client refused to ask.
    #[error("{message}")]
    Request {
        code: i64,
        message: String,
        data: Option<Value>,
    },
    #[error("Failed to spawn ACP process for command: {command}")]
    Spawn { command: String, detail: String },
    #[error("ACP process exited{how}{stderr}")]
    Exited { how: String, stderr: String },
    #[error("ACP input stream ended.")]
    Ended,
    #[error("The agent sent a protocol line that is too large.")]
    LineTooLong,
    /// The client gave up on the agent.
    #[error("ACP transport operation failed for method {method}: {detail}.")]
    Transport { method: String, detail: String },
}

impl AcpError {
    pub fn request(code: i64, message: impl Into<String>) -> Self {
        Self::Request {
            code,
            message: message.into(),
            data: None,
        }
    }

    #[must_use]
    pub fn code(&self) -> Option<i64> {
        match self {
            Self::Request { code, .. } => Some(*code),
            _ => None,
        }
    }
}
