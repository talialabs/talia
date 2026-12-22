//! `projects.mutate` (`ws.ts` `projectsMutate`, `project/ProjectMutation.ts`).

use std::sync::Arc;

use serde_json::Value;
use talia_app::{RpcError, RpcRequest};
use talia_contracts::{CommandId, lit};
use talia_contracts_rpc::{ProjectMutation, ProjectMutationError};

use crate::error::{Defect, Operation, ProjectError};
use crate::rows::ProjectRow;
use crate::service::Projects;

/// Makes the change. A client that leaves must not leave it half made.
pub(crate) async fn apply(
    projects: Arc<Projects>,
    mutation: ProjectMutation,
) -> Result<ProjectRow, ProjectError> {
    let task = tokio::spawn(async move {
        match &mutation {
            ProjectMutation::ProjectCreate(create) => projects.create(create).await,
            ProjectMutation::ProjectUpdate(update) => projects.update(update).await,
            ProjectMutation::ProjectDelete(delete) => projects.delete(delete).await,
        }
    });
    task.await.unwrap_or_else(|error| {
        Err(ProjectError::Operation {
            operation: Operation::DispatchProjectCommand,
            project_id: None,
            cause: Defect::of(&error),
        })
    })
}

/// Whether the change carries scripts; a `null` is none
/// (`requiredScopesForProjectMutation`).
pub(crate) fn changes_scripts(mutation: &ProjectMutation) -> bool {
    match mutation {
        ProjectMutation::ProjectCreate(create) => matches!(create.scripts, Some(Some(_))),
        ProjectMutation::ProjectUpdate(update) => matches!(update.scripts, Some(Some(_))),
        ProjectMutation::ProjectDelete(_) => false,
    }
}

fn command_id(mutation: &ProjectMutation) -> &CommandId {
    match mutation {
        ProjectMutation::ProjectCreate(create) => &create.command_id,
        ProjectMutation::ProjectUpdate(update) => &update.command_id,
        ProjectMutation::ProjectDelete(delete) => &delete.command_id,
    }
}

fn die(error: impl std::fmt::Display) -> RpcError {
    RpcError::Die(error.to_string())
}

/// Answers one call: the project as it is now, or a `ProjectMutationError`.
pub(crate) async fn mutate(
    projects: Arc<Projects>,
    request: RpcRequest,
) -> Result<Value, RpcError> {
    // Upstream's defect carries its schema error's text; this one is serde's.
    let mutation: ProjectMutation = serde_json::from_value(request.payload).map_err(die)?;
    let command_id = command_id(&mutation).clone();
    match apply(Arc::clone(&projects), mutation).await {
        Ok(row) => serde_json::to_value(projects.hydrated(&row).map_err(die)?).map_err(die),
        Err(error) => {
            let failure = ProjectMutationError {
                tag: lit::ProjectMutationError,
                command_id,
                message: error.mutation_message(),
                cause: Some(Some(error.defect().into_value())),
            };
            Err(RpcError::Fail(serde_json::to_value(failure).map_err(die)?))
        }
    }
}
