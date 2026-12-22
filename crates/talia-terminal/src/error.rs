//! `TerminalError`, as clients receive it.

use serde::Serialize;
use serde_json::{Value, json};
use talia_app::RpcError;
use talia_contracts::{ProviderInstanceId, lit};
use talia_contracts_rpc as wire;

#[derive(Debug, thiserror::Error)]
pub enum TerminalError {
    #[error(
        "Terminal folder does not exist: {cwd}. Restore the folder at this path before retrying."
    )]
    CwdNotFound { cwd: String },
    #[error("Terminal folder is not a directory: {cwd}")]
    CwdNotDirectory { cwd: String },
    #[error("Failed to access terminal cwd: {cwd}")]
    CwdStat {
        cwd: String,
        #[source]
        cause: std::io::Error,
    },
    #[error("Failed to {} terminal history: {thread_id}, {terminal_id}", operation.as_str())]
    History {
        operation: wire::TerminalHistoryErrorOperation,
        thread_id: String,
        terminal_id: String,
        #[source]
        cause: std::io::Error,
    },
    #[error("Unknown terminal session: {thread_id}, {terminal_id}")]
    SessionLookup {
        thread_id: String,
        terminal_id: String,
    },
    #[error("Unknown provider instance: {id}")]
    ProviderInstanceNotFound { id: ProviderInstanceId },
    #[error("Terminal is not running: {thread_id}, {terminal_id}")]
    NotRunning {
        thread_id: String,
        terminal_id: String,
    },
    #[error("The terminal process has changed.")]
    ProcessChanged,
    #[error("Terminal write failed: {thread_id}, {terminal_id}: {cause}")]
    Write {
        thread_id: String,
        terminal_id: String,
        pid: i32,
        /// One of upstream's fixed sentences, or what the system said.
        cause: Value,
    },
    #[error("Terminal resize failed: {thread_id}, {terminal_id}")]
    Resize {
        thread_id: String,
        terminal_id: String,
        pid: i32,
        cols: u16,
        rows: u16,
        #[source]
        cause: std::io::Error,
    },
}

/// An error as Effect's `Schema.Defect` writes it.
pub(crate) fn defect(error: &std::io::Error) -> Value {
    json!({ "name": "Error", "message": error.to_string() })
}

fn encoded(error: impl Serialize) -> RpcError {
    match serde_json::to_value(error) {
        Ok(error) => RpcError::Fail(error),
        Err(error) => RpcError::Die(error.to_string()),
    }
}

impl From<TerminalError> for RpcError {
    fn from(error: TerminalError) -> Self {
        match error {
            TerminalError::CwdNotFound { cwd } => encoded(wire::TerminalCwdNotFoundError {
                tag: lit::TerminalCwdNotFoundError,
                cwd,
            }),
            TerminalError::CwdNotDirectory { cwd } => {
                encoded(wire::TerminalCwdNotDirectoryError {
                    tag: lit::TerminalCwdNotDirectoryError,
                    cwd,
                })
            }
            TerminalError::CwdStat { cwd, cause } => encoded(wire::TerminalCwdStatError {
                tag: lit::TerminalCwdStatError,
                cwd,
                cause: defect(&cause),
            }),
            TerminalError::History {
                operation,
                thread_id,
                terminal_id,
                cause,
            } => encoded(wire::TerminalHistoryError {
                tag: lit::TerminalHistoryError,
                operation,
                thread_id,
                terminal_id,
                cause: Some(Some(defect(&cause))),
            }),
            TerminalError::SessionLookup {
                thread_id,
                terminal_id,
            } => encoded(wire::TerminalSessionLookupError {
                tag: lit::TerminalSessionLookupError,
                thread_id,
                terminal_id,
            }),
            TerminalError::ProviderInstanceNotFound { id } => {
                encoded(wire::TerminalProviderInstanceNotFoundError {
                    tag: lit::TerminalProviderInstanceNotFoundError,
                    provider_instance_id: id,
                })
            }
            TerminalError::NotRunning {
                thread_id,
                terminal_id,
            } => encoded(wire::TerminalNotRunningError {
                tag: lit::TerminalNotRunningError,
                thread_id,
                terminal_id,
            }),
            TerminalError::ProcessChanged => encoded(wire::TerminalProcessChangedError {
                tag: lit::TerminalProcessChangedError,
            }),
            TerminalError::Write {
                thread_id,
                terminal_id,
                pid,
                cause,
            } => encoded(wire::TerminalWriteError {
                tag: lit::TerminalWriteError,
                thread_id,
                terminal_id,
                terminal_pid: f64::from(pid).into(),
                cause,
            }),
            TerminalError::Resize {
                thread_id,
                terminal_id,
                pid,
                cols,
                rows,
                cause,
            } => encoded(wire::TerminalResizeError {
                tag: lit::TerminalResizeError,
                thread_id,
                terminal_id,
                terminal_pid: f64::from(pid).into(),
                cols: cols.into(),
                rows: rows.into(),
                cause: defect(&cause),
            }),
        }
    }
}
