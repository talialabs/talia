//! What a project change can fail with, and how `projects.mutate` writes it.

use serde_json::{Value, json};

/// An error as Effect's `Schema.Defect` writes it: `{name, message, cause?}`,
/// or a bare string for a cause that was only a text.
#[derive(Clone, Debug, PartialEq)]
pub struct Defect(Value);

impl Defect {
    pub fn new(name: &str, message: impl Into<String>) -> Self {
        Self(json!({ "name": name, "message": message.into() }))
    }

    pub fn because(mut self, cause: Defect) -> Self {
        if let Value::Object(error) = &mut self.0 {
            error.insert("cause".to_owned(), cause.0);
        }
        self
    }

    pub fn text(text: impl Into<String>) -> Self {
        Self(Value::String(text.into()))
    }

    /// An error of talia's own that upstream has no counterpart for.
    pub fn of(error: &dyn std::error::Error) -> Self {
        Self::new("Error", error.to_string())
    }

    pub fn into_value(self) -> Value {
        self.0
    }

    pub(crate) fn message(&self) -> &str {
        match &self.0 {
            Value::String(text) => text,
            error => error["message"].as_str().unwrap_or_default(),
        }
    }
}

/// `ProjectOperationError.operation`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Operation {
    NormalizeWorkspace,
    ReadProject,
    ListProjects,
    ListThreads,
    DeleteThread,
    DispatchProjectCommand,
}

impl Operation {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::NormalizeWorkspace => "normalize-workspace",
            Self::ReadProject => "read-project",
            Self::ListProjects => "list-projects",
            Self::ListThreads => "list-threads",
            Self::DeleteThread => "delete-thread",
            Self::DispatchProjectCommand => "dispatch-project-command",
        }
    }
}

fn for_project(project_id: &Option<String>) -> String {
    project_id
        .as_ref()
        .map(|id| format!(" for {id}"))
        .unwrap_or_default()
}

/// `ProjectServiceError`.
#[derive(Clone, Debug, thiserror::Error)]
pub enum ProjectError {
    #[error("Project {project_id} was not found.")]
    NotFound { project_id: String },
    #[error("Workspace {workspace_root} already belongs to project {conflicting_project_id}.")]
    Conflict {
        project_id: String,
        workspace_root: String,
        conflicting_project_id: String,
    },
    #[error("Project {project_id} is not empty.")]
    NotEmpty { project_id: String },
    /// The project's rules refuse the input.
    #[error("{detail}")]
    Invalid { project_id: String, detail: String },
    #[error("Project operation '{}' failed{}.", operation.as_str(), for_project(project_id))]
    Operation {
        operation: Operation,
        project_id: Option<String>,
        cause: Defect,
    },
}

impl ProjectError {
    /// The message, and for a failed operation what made it fail.
    pub(crate) fn explained(&self) -> String {
        match self {
            Self::Operation { cause, .. } => format!("{self} {}", cause.message()),
            _ => self.to_string(),
        }
    }

    pub(crate) fn operation(
        operation: Operation,
        project_id: &str,
        error: impl std::error::Error,
    ) -> Self {
        Self::Operation {
            operation,
            project_id: Some(project_id.to_owned()),
            cause: Defect::of(&error),
        }
    }

    /// The projects could not be read, or one of them could not be written out.
    pub(crate) fn unlisted(error: impl std::error::Error) -> Self {
        Self::Operation {
            operation: Operation::ListProjects,
            project_id: None,
            cause: Defect::of(&error),
        }
    }

    pub(crate) fn unreadable(error: crate::rows::RowError) -> Self {
        Self::Operation {
            operation: Operation::ReadProject,
            project_id: None,
            cause: Defect::of(&error),
        }
    }

    fn name(&self) -> &'static str {
        match self {
            Self::NotFound { .. } => "ProjectNotFoundError",
            Self::Conflict { .. } => "ProjectConflictError",
            Self::NotEmpty { .. } => "ProjectNotEmptyError",
            Self::Invalid { .. } => "ProjectInvalidError",
            Self::Operation { .. } => "ProjectOperationError",
        }
    }

    /// `ProjectMutationError.message`: only refusals the user can act on say why.
    pub fn mutation_message(&self) -> String {
        match self {
            Self::NotEmpty { .. } | Self::Invalid { .. } => self.to_string(),
            _ => "Failed to mutate project.".to_owned(),
        }
    }

    /// The error as `ProjectMutationError.cause`.
    pub fn defect(&self) -> Defect {
        let defect = Defect::new(self.name(), self.to_string());
        match self {
            Self::Operation { cause, .. } => {
                tracing::debug!(cause = cause.message(), "{self}");
                defect.because(cause.clone())
            }
            _ => defect,
        }
    }
}
