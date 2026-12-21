use std::sync::Arc;

use crate::transport::ExitStatus;

/// Why a query, or one request of it, failed.
#[derive(Debug, Clone, thiserror::Error)]
pub enum Error {
    /// The options contradict each other.
    #[error("{0}")]
    Options(String),
    /// The CLI could not be started.
    #[error("Failed to spawn Claude Code process: {0}")]
    Spawn(Arc<std::io::Error>),
    /// The CLI exited with a failure.
    #[error("{}", status.describe())]
    Exited {
        status: ExitStatus,
        /// The last 2048 characters the CLI wrote to stderr.
        stderr: String,
    },
    /// The CLI exited with a failure after reporting why in a result.
    #[error("Claude Code returned an error result: {message}")]
    ErrorResult {
        message: String,
        startup_failure_reason: Option<String>,
        status: ExitStatus,
        stderr: String,
    },
    /// The CLI answered a control request with an error.
    #[error("{0}")]
    Control(String),
    #[error("Query closed before response received")]
    Closed,
    /// The caller cancelled the request.
    #[error("Control request aborted")]
    Cancelled,
    #[error("Control request timed out")]
    Timeout,
    /// The CLI answered with a shape this client cannot read.
    #[error("Unexpected {subtype} response: {message}")]
    Response {
        subtype: &'static str,
        message: String,
    },
    #[error("Claude Code pipe failed: {0}")]
    Io(Arc<std::io::Error>),
}
