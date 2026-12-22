use serde_json::{Map, Value};

/// `ScheduledTaskError`: what a client, or an agent, is told.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{message}")]
pub struct TaskError {
    pub message: String,
    pub task_id: Option<String>,
}

impl TaskError {
    pub(crate) fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            task_id: None,
        }
    }

    pub(crate) fn of(task_id: &str, message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            task_id: Some(task_id.to_owned()),
        }
    }

    pub(crate) fn not_found(task_id: &str) -> Self {
        Self::of(task_id, "Schedule task not found.")
    }

    /// The error as the RPC sends it.
    #[must_use]
    pub fn wire(&self) -> Value {
        let mut wire = Map::new();
        wire.insert("_tag".into(), "ScheduledTaskError".into());
        wire.insert("message".into(), self.message.as_str().into());
        if let Some(task_id) = &self.task_id {
            wire.insert("taskId".into(), task_id.as_str().into());
        }
        wire.into()
    }
}

/// An error inside a step that upstream reports under one message.
#[derive(Debug, thiserror::Error)]
pub(crate) enum Failure {
    #[error(transparent)]
    Task(#[from] TaskError),
    #[error(transparent)]
    Store(#[from] talia_store::Error),
}

impl Failure {
    /// The refusal as it is, and anything else under `message`.
    pub(crate) fn told(self, task_id: Option<&str>, message: &str) -> TaskError {
        match self {
            Self::Task(error) => error,
            Self::Store(error) => {
                tracing::warn!(?task_id, %error, "{message}");
                TaskError {
                    message: message.to_owned(),
                    task_id: task_id.map(str::to_owned),
                }
            }
        }
    }
}
