//! Why an action stopped: what the client gets, and the sentence its last
//! progress event carries (the error's `message` upstream).

use serde_json::Value;
use talia_app::RpcError;
use talia_contracts::lit;
use talia_contracts_rpc::{GitManagerError, GitManagerFailureReason, TextGenerationError};

use crate::errors;

#[derive(Debug)]
pub(crate) struct Failed {
    pub message: String,
    pub error: RpcError,
}

impl From<talia_git::Error> for Failed {
    fn from(error: talia_git::Error) -> Self {
        Self {
            message: error.to_string(),
            error: errors::git(error),
        }
    }
}

/// An error another crate made, with the sentence its class would give it.
impl From<RpcError> for Failed {
    fn from(error: RpcError) -> Self {
        let message = match &error {
            RpcError::Fail(value) => {
                let text = |name: &str| value[name].as_str().unwrap_or_default();
                let tag = text("_tag");
                let (operation, detail) = (text("operation"), text("detail"));
                match tag {
                    "GitCommandError" => {
                        format!(
                            "Git command failed in {operation} ({}): {detail}",
                            text("cwd")
                        )
                    }
                    "GitManagerError" => format!("Git manager failed in {operation}: {detail}"),
                    _ => format!("{tag}: {detail}"),
                }
            }
            other => other.to_string(),
        };
        Self { message, error }
    }
}

pub(crate) fn manager(
    operation: &str,
    cwd: &str,
    detail: impl Into<String>,
    reason: Option<GitManagerFailureReason>,
    cause: Option<Value>,
) -> Failed {
    let detail = detail.into();
    Failed {
        message: format!("Git manager failed in {operation}: {detail}"),
        error: errors::fail(GitManagerError {
            tag: lit::GitManagerError,
            operation: operation.to_owned(),
            cwd: cwd.to_owned(),
            reason,
            detail,
            cause: cause.map(Some),
        }),
    }
}

pub(crate) fn unwritten(detail: impl Into<String>) -> Failed {
    const OPERATION: &str = "generateCommitMessage";
    let detail = detail.into();
    Failed {
        message: format!("Text generation failed in {OPERATION}: {detail}"),
        error: errors::fail(TextGenerationError {
            tag: lit::TextGenerationError,
            operation: OPERATION.to_owned(),
            detail,
            cause: None,
        }),
    }
}
