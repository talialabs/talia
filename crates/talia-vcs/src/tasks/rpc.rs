//! `workspace.taskFolder`, `addTaskFolderRepository`, `layoutCommands` and
//! `approveLayoutCommands`, and the task folders behind `vcs.createWorktree`
//! and `vcs.removeWorktree`.

use std::path::Path;

use serde_json::{Value, json};
use talia_app::RpcError;
use talia_contracts_rpc::{
    VcsCreateWorktreePayload, WorkspaceAddTaskFolderRepositoryInput,
    WorkspaceApproveLayoutCommandsInput, WorkspaceLayoutCommandsInput, WorkspaceTaskFolderInput,
    WorktreeLayoutCommandKind as Kind,
};
use talia_model::ProjectId;
use tokio_util::sync::CancellationToken;

use super::layout::{Asker, Commands};
use super::plan::Chosen;
use super::repositories::project_file;
use super::{Creation, Operation, TaskError, approvals, failed, store};
use crate::feature::Services;
use crate::records;
use crate::rpc::encode;

impl Services {
    pub(crate) async fn task_folder(
        &self,
        input: WorkspaceTaskFolderInput,
    ) -> Result<Value, RpcError> {
        let path = input.worktree_path.as_str();
        let found = store::find_containing(&self.store, path).await?;
        Ok(json!({ "taskFolder": found }))
    }

    pub(crate) async fn add_task_folder_repository(
        &self,
        input: WorkspaceAddTaskFolderRepositoryInput,
    ) -> Result<Value, RpcError> {
        let path = input.repository_path.as_str();
        let folder = self.add_task_repository(&input.thread_id, path).await?;
        encode(folder)
    }

    /// The project's commands as its `t3.json` holds them now.
    async fn declared_commands(&self, project_id: &ProjectId) -> Result<Value, RpcError> {
        let id = project_id.as_str();
        let project = records::project(&self.store, id).await;
        let project = project.map_err(failed(Operation::Read, "Could not read the project"))?;
        let project = project.ok_or_else(|| {
            TaskError::new(Operation::Read, format!("Project {id} was not found."))
        })?;
        let file = project_file(Path::new(&project.workspace_root)).unwrap_or_default();
        let mut commands = Vec::new();
        for (kind, command) in [(Kind::Create, file.create), (Kind::Remove, file.remove)] {
            let Some(command) = command else {
                continue;
            };
            let approved = approvals::is_approved(&self.store, id, kind.as_str(), &command);
            commands.push(json!({
                "kind": kind.as_str(),
                "command": command,
                "approved": approved.await?,
            }));
        }
        Ok(json!({ "commands": commands }))
    }

    pub(crate) async fn layout_commands(
        &self,
        input: WorkspaceLayoutCommandsInput,
    ) -> Result<Value, RpcError> {
        self.declared_commands(&input.project_id).await
    }

    /// The one place an approval is recorded: a person's client.
    pub(crate) async fn approve_layout_commands(
        &self,
        input: WorkspaceApproveLayoutCommandsInput,
    ) -> Result<Value, RpcError> {
        for approval in &input.approvals {
            approvals::set(
                &self.store,
                input.project_id.as_str(),
                approval.kind.as_str(),
                approval.command.as_deref(),
                self.env.now().to_string(),
            )
            .await?;
        }
        self.declared_commands(&input.project_id).await
    }

    /// `createForProjectFolder`: the worktree a client asks for in the folder
    /// of a project with several repositories is a task folder. `None` for one
    /// that names its path or checks out a branch that is there.
    pub(crate) async fn create_for_project_folder(
        &self,
        input: &VcsCreateWorktreePayload,
        commands: Commands,
    ) -> Result<Option<(String, String)>, TaskError> {
        let name = input.new_ref_name.as_ref().and_then(Option::as_ref);
        let Some(branch) = name else {
            return Ok(None);
        };
        let unread = failed(Operation::Plan, "Could not read the project");
        let project = records::project_at(&self.store, input.cwd.as_str()).await;
        let Some(project) = project.map_err(unread)? else {
            return Ok(None);
        };
        let id = project.project_id.as_str();
        let plan = self.plan_task_folder(id, Chosen::default()).await?;
        let Some(mut plan) = plan else {
            return Ok(None);
        };
        // The result has no room for a warning, so nothing is left out
        // unannounced.
        plan.optional.clear();
        let reference = input.ref_name.to_string();
        let base = input.base_ref_name.as_ref().and_then(Option::as_ref);
        let base = base.map_or_else(|| reference.clone(), ToString::to_string);
        let created = self
            .create_task_folder(Creation {
                start_from_origin: self.starts_from_origin(&project.project_id),
                plan,
                branch: branch.to_string(),
                project_start: (reference, base.clone()),
                base_branch: Some(base),
                hooks: true,
                asker: Asker::Request(commands),
                cancel: CancellationToken::new(),
                progress: None,
                on_claimed: None,
                on_repository: None,
            })
            .await?;
        Ok(Some((created.folder.project_path, created.branch)))
    }
}
