//! The kernel's `ProjectActions`: what the agents' tools do to projects, as
//! the app's calls do it (`toolkits/project`).

use std::sync::Arc;

use async_trait::async_trait;
use serde_json::Value;
use talia_contracts::Project;
use talia_contracts_rpc::ProjectMutation;
use talia_kernel::{Cause, ProjectActions, cause};
use talia_model::ProjectId;

use crate::clones::Clones;
use crate::error::ProjectError;
use crate::managed::Managed;
use crate::rows::ProjectRow;
use crate::service::Projects;

pub(crate) struct Actions {
    pub projects: Arc<Projects>,
    pub clones: Arc<Clones>,
    pub managed: Arc<Managed>,
}

/// What the agent is told of a refused command (`projectFailure`).
fn told(error: &ProjectError) -> Option<String> {
    let text = match error {
        ProjectError::Operation { .. } => return None,
        ProjectError::Invalid { detail, .. } => return Some(detail.clone()),
        ProjectError::NotFound { .. } => "The project was not found.",
        ProjectError::Conflict { .. } => "The workspace is already registered to a project.",
        ProjectError::NotEmpty { .. } => {
            "The project is not empty; force=true is required to delete it."
        }
    };
    Some(text.to_owned())
}

impl Actions {
    /// The row as clients see it, its repository looked up.
    async fn shown(&self, row: &ProjectRow) -> Result<Project, Cause> {
        let mut project = self.projects.hydrated(row).map_err(cause)?;
        if project.repository_identity == Some(None) {
            let known = self.projects.identities.read(&row.workspace_root).await;
            project.repository_identity = Some(known);
        }
        Ok(project)
    }
}

#[async_trait]
impl ProjectActions for Actions {
    async fn read(&self, project_id: &ProjectId) -> Result<Option<Project>, Cause> {
        let row = self.projects.row(project_id.as_str()).await;
        match row.map_err(cause)?.filter(|row| row.deleted_at.is_none()) {
            Some(row) => self.shown(&row).await.map(Some),
            None => Ok(None),
        }
    }

    async fn arrived(&self, project_ids: &[ProjectId]) -> Result<(), Cause> {
        let ids = project_ids.iter().map(|id| id.as_str().to_owned());
        self.projects.arrived(ids.collect()).await.map_err(cause)
    }

    async fn mutate(&self, command: Value) -> Result<Project, Option<String>> {
        let mutation: ProjectMutation =
            serde_json::from_value(command).map_err(|error| Some(error.to_string()))?;
        let projects = Arc::clone(&self.projects);
        let done = crate::rpc::apply(projects, Arc::clone(&self.clones), mutation, None).await;
        let row = done.map_err(|error| told(&error))?;
        self.shown(&row).await.map_err(|_| None)
    }

    async fn create_named(&self, title: &str) -> Result<(Project, Option<String>), String> {
        let managed = Arc::clone(&self.managed);
        let name = title.to_owned();
        // A caller that leaves must not leave a half made folder.
        let made = tokio::spawn(async move { managed.create_named(&name).await });
        let lost = || "The project could not be created.".to_owned();
        let made = made.await.map_err(|_| lost())?;
        let made = made.map_err(|refused| refused.message().to_owned())?;
        let project = self.read(&made.project_id).await;
        let project = project.ok().flatten().ok_or_else(lost)?;
        Ok((project, made.commit_error))
    }
}
