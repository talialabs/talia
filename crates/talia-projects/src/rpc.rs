//! `projects.mutate` (`ws.ts` `projectsMutate`, `project/ProjectMutation.ts`),
//! and the calls that make project folders (`projects.ensureScratch`,
//! `projects.createNew`, `projects.createFromThread`) and the move of a thread
//! (`threads.moveWorkspace`).

use std::sync::Arc;

use serde_json::{Value, json};
use talia_app::{RpcError, RpcRequest};
use talia_contracts::{CommandId, lit};
use talia_contracts_rpc::{
    ProjectCreateFromThreadInput, ProjectCreateNewInput, ProjectMutation, ProjectMutationError,
    ThreadsMoveWorkspacePayload,
};

use crate::clones::Clones;
use crate::error::{Defect, Operation, ProjectError};
use crate::input;
use crate::managed::{Managed, Refused};
use crate::rows::ProjectRow;
use crate::service::Projects;
use crate::workspace::Workspace;

/// Makes the change. A client that leaves must not leave it half made, and a
/// deleted project takes its clone along (`mutateProjectWithClone`). `picture` is an upload that
/// becomes the icon of an updated project.
pub(crate) async fn apply(
    projects: Arc<Projects>,
    clones: Arc<Clones>,
    mutation: ProjectMutation,
    picture: Option<String>,
) -> Result<ProjectRow, ProjectError> {
    let task = tokio::spawn(async move {
        match &mutation {
            ProjectMutation::ProjectCreate(create) => projects.create(create).await,
            ProjectMutation::ProjectUpdate(update) => match &picture {
                Some(upload) => projects.update_with_picture(update, upload).await,
                None => projects.update(update).await,
            },
            ProjectMutation::ProjectDelete(delete) => {
                let deleted = projects.delete(delete).await?;
                clones.discard(delete.project_id.as_str()).await;
                Ok(deleted)
            }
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
    clones: Arc<Clones>,
    request: RpcRequest,
) -> Result<Value, RpcError> {
    let picture = match request.payload.get("faviconUpload") {
        Some(Value::String(upload)) => Some(upload.clone()),
        Some(_) => return Err(die("Invalid faviconUpload")),
        None => None,
    };
    // Upstream's defect carries its schema error's text; this one is serde's.
    let mutation: ProjectMutation = serde_json::from_value(request.payload).map_err(die)?;
    input::check(&serde_json::to_value(&mutation).map_err(die)?).map_err(die)?;
    if picture.is_some() && !matches!(mutation, ProjectMutation::ProjectUpdate(_)) {
        return Err(die("faviconUpload is only for project.update"));
    }
    let command_id = command_id(&mutation).clone();
    match apply(Arc::clone(&projects), clones, mutation, picture).await {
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

/// Runs a call to its end even if the client leaves, and answers a refusal as
/// `ws.ts` does.
async fn finish<F>(work: F) -> Result<Value, RpcError>
where
    F: Future<Output = Result<Value, Refused>> + Send + 'static,
{
    match tokio::spawn(work).await {
        Ok(done) => done.map_err(|refused| RpcError::Fail(refused.into_wire())),
        Err(error) => Err(die(error)),
    }
}

/// `projects.ensureScratch`.
pub(crate) async fn ensure_scratch(managed: Arc<Managed>) -> Result<Value, RpcError> {
    finish(async move {
        let project_id = managed.ensure_scratch().await?;
        Ok(json!({ "projectId": project_id }))
    })
    .await
}

/// `projects.createNew`.
pub(crate) async fn create_new(
    managed: Arc<Managed>,
    request: RpcRequest,
) -> Result<Value, RpcError> {
    let input: ProjectCreateNewInput = serde_json::from_value(request.payload).map_err(die)?;
    finish(async move {
        let made = managed.create_named(input.name.as_str()).await?;
        let mut answer = json!({
            "projectId": made.project_id,
            "workspaceRoot": made.workspace_root,
        });
        if let Some(why) = made.commit_error {
            answer["commitError"] = why.into();
        }
        Ok(answer)
    })
    .await
}

/// `projects.createFromThread`.
pub(crate) async fn create_from_thread(
    workspace: Arc<Workspace>,
    request: RpcRequest,
) -> Result<Value, RpcError> {
    let input: ProjectCreateFromThreadInput =
        serde_json::from_value(request.payload).map_err(die)?;
    finish(async move {
        let project_id = workspace.promote(&input.thread_id).await?;
        Ok(json!({ "projectId": project_id }))
    })
    .await
}

/// `threads.moveWorkspace`.
pub(crate) async fn move_workspace(
    workspace: Arc<Workspace>,
    request: RpcRequest,
) -> Result<Value, RpcError> {
    let input: ThreadsMoveWorkspacePayload =
        serde_json::from_value(request.payload).map_err(die)?;
    finish(async move {
        let moved = workspace
            .move_workspace(&input.thread_id, &input.target)
            .await?;
        Ok(json!({ "projectId": moved.project_id, "cwd": moved.cwd }))
    })
    .await
}
