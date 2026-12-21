//! `projects.mutate` (`ws.ts` `projectsMutate`, `project/ProjectMutation.ts`).

use std::sync::Arc;

use serde_json::Value;
use talia_app::{RpcError, RpcRequest};
use talia_contracts::{CommandId, lit};
use talia_contracts_rpc::{ProjectMutation, ProjectMutationError};

use crate::error::ProjectError;
use crate::service::Projects;

async fn apply(
    projects: &Projects,
    mutation: &ProjectMutation,
) -> Result<crate::rows::ProjectRow, ProjectError> {
    match mutation {
        ProjectMutation::ProjectCreate(create) => projects.create(create).await,
        ProjectMutation::ProjectUpdate(update) => projects.update(update).await,
        ProjectMutation::ProjectDelete(delete) => projects.delete(delete).await,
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
    // A client that leaves must not leave a change half made.
    let task = tokio::spawn(async move {
        let done = apply(&projects, &mutation).await;
        match done {
            Ok(row) => serde_json::to_value(row.to_project().map_err(die)?).map_err(die),
            Err(error) => {
                let failure = ProjectMutationError {
                    tag: lit::ProjectMutationError,
                    command_id: command_id(&mutation).clone(),
                    message: error.mutation_message(),
                    cause: Some(Some(error.defect().into_value())),
                };
                Err(RpcError::Fail(serde_json::to_value(failure).map_err(die)?))
            }
        }
    });
    task.await.map_err(die)?
}
