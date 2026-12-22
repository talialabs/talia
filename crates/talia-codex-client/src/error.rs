//! What can go wrong between talia and an app-server (`errors.ts`). The
//! messages are upstream's: some reach the user.

use std::io;
use std::sync::Arc;

use serde_json::Value;

/// The JSON-RPC error codes this side uses.
pub mod codes {
    pub const INVALID_REQUEST: i64 = -32600;
    pub const METHOD_NOT_FOUND: i64 = -32601;
    pub const INVALID_PARAMS: i64 = -32602;
    pub const INTERNAL: i64 = -32603;
    pub const OVERLOADED: i64 = -32001;
}

/// An error one side answered a request with (`CodexAppServerRequestError`).
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
#[error("{message}")]
pub struct RequestError {
    pub code: i64,
    pub message: String,
    pub data: Option<Value>,
    /// The method Codex refused. `None` for an error made here.
    pub method: Option<String>,
}

impl RequestError {
    pub fn new(code: i64, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            data: None,
            method: None,
        }
    }

    pub fn internal(message: impl Into<String>) -> Self {
        Self::new(codes::INTERNAL, message)
    }

    pub fn method_not_found(method: &str) -> Self {
        Self::new(
            codes::METHOD_NOT_FOUND,
            format!("Method not found: {method}"),
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransportOperation {
    ReadInput,
    WriteOutput,
    ReadExitStatus,
}

impl TransportOperation {
    fn as_str(self) -> &'static str {
        match self {
            Self::ReadInput => "read-input-stream",
            Self::WriteOutput => "write-output-stream",
            Self::ReadExitStatus => "read-process-exit-status",
        }
    }
}

#[derive(Clone, Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Request(Box<RequestError>),
    #[error("Failed to spawn Codex App Server process for command: {command}")]
    Spawn {
        command: String,
        #[source]
        cause: Arc<io::Error>,
    },
    #[error("{}", exited(*code, signal.as_deref(), stderr.as_deref()))]
    Exited {
        code: Option<i32>,
        /// Its name, such as `SIGKILL`.
        signal: Option<String>,
        stderr: Option<String>,
    },
    /// More than [`crate::client::MAX_STRAY_LINES`] lines in a row were not
    /// messages.
    #[error("Codex App Server protocol operation '{operation}' failed.")]
    Parse { operation: &'static str },
    #[error("Codex App Server transport operation '{}' failed.", operation.as_str())]
    Transport {
        operation: TransportOperation,
        #[source]
        cause: Arc<io::Error>,
    },
    #[error("Codex App Server input stream ended.")]
    InputEnded,
}

impl From<RequestError> for Error {
    fn from(error: RequestError) -> Self {
        Self::Request(Box::new(error))
    }
}

impl Error {
    /// What Codex answered, if it answered.
    pub fn as_request(&self) -> Option<&RequestError> {
        match self {
            Self::Request(error) => Some(error),
            _ => None,
        }
    }
}

fn exited(code: Option<i32>, signal: Option<&str>, stderr: Option<&str>) -> String {
    let base = match (signal, code) {
        (Some(signal), _) => format!("Codex App Server process exited after signal {signal}"),
        (None, None) => "Codex App Server process exited".to_owned(),
        (None, Some(code)) => format!("Codex App Server process exited with code {code}"),
    };
    match stderr {
        Some(stderr) => format!("{base}: {stderr}"),
        None => base,
    }
}
