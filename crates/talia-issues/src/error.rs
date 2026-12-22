//! What the issue calls fail with (`IssueUnavailableError` and
//! `IssueOperationError`, `contracts/src/issue.ts`).

use serde_json::{Map, Value, json};
use talia_app::RpcError;

use crate::tracker::{Reason, TrackerError};

/// Why a tracker cannot be read at all for a project.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unavailable {
    ToolMissing,
    Unauthenticated,
    TrackerUnsupported,
}

impl Unavailable {
    fn as_str(self) -> &'static str {
        match self {
            Self::ToolMissing => "tool-missing",
            Self::Unauthenticated => "unauthenticated",
            Self::TrackerUnsupported => "tracker-unsupported",
        }
    }
}

#[derive(Clone, Debug, thiserror::Error)]
pub enum IssueError {
    #[error("issues cannot be read: {}", reason.as_str())]
    Unavailable {
        reason: Unavailable,
        tracker: Option<String>,
    },
    #[error("Issue operation {operation} failed: {detail}")]
    Operation {
        operation: &'static str,
        detail: String,
        reason: Option<&'static str>,
        retry_at: Option<i64>,
    },
}

impl IssueError {
    pub fn operation(operation: &'static str, detail: impl Into<String>) -> Self {
        Self::Operation {
            operation,
            detail: detail.into(),
            reason: None,
            retry_at: None,
        }
    }

    /// `this tracker does not support …`.
    pub fn unsupported(operation: &'static str, what: &str) -> Self {
        Self::operation(operation, format!("This tracker does not support {what}."))
    }

    /// A reference to another scope than the project's own is for reading.
    pub fn read_only(operation: &'static str) -> Self {
        Self::Operation {
            operation,
            detail: "This issue belongs to a repository outside the selected project and cannot be changed from here."
                .to_owned(),
            reason: Some("read-only"),
            retry_at: None,
        }
    }

    pub fn unsupported_tracker() -> Self {
        Self::Unavailable {
            reason: Unavailable::TrackerUnsupported,
            tracker: None,
        }
    }

    /// `toIssueError`: what a tracker's failure is to the caller.
    pub fn from_tracker(operation: &'static str, tracker: &str, error: &TrackerError) -> Self {
        let unavailable = match error.reason {
            Reason::MissingTool => Some(Unavailable::ToolMissing),
            Reason::Unauthenticated => Some(Unavailable::Unauthenticated),
            _ => None,
        };
        if let Some(reason) = unavailable {
            return Self::Unavailable {
                reason,
                tracker: Some(tracker.to_owned()),
            };
        }
        Self::Operation {
            operation,
            detail: error.shown(),
            reason: match error.reason {
                Reason::NotFound => Some("not-found"),
                Reason::RateLimited => Some("rate-limited"),
                _ => None,
            },
            retry_at: error.retry_at,
        }
    }

    /// The error as the client reads it.
    pub fn to_value(&self) -> Value {
        let mut value = Map::new();
        match self {
            Self::Unavailable { reason, tracker } => {
                value.insert("_tag".into(), json!("IssueUnavailableError"));
                value.insert("reason".into(), json!(reason.as_str()));
                if let Some(tracker) = tracker {
                    value.insert("tracker".into(), json!(tracker));
                }
            }
            Self::Operation {
                operation,
                detail,
                reason,
                retry_at,
            } => {
                value.insert("_tag".into(), json!("IssueOperationError"));
                value.insert("operation".into(), json!(operation));
                value.insert("detail".into(), json!(detail));
                if let Some(reason) = reason {
                    value.insert("reason".into(), json!(reason));
                }
                if let Some(at) = retry_at {
                    value.insert("retryAt".into(), json!(at));
                }
            }
        }
        Value::Object(value)
    }
}

impl From<IssueError> for RpcError {
    fn from(error: IssueError) -> Self {
        RpcError::Fail(error.to_value())
    }
}
