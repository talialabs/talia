//! Which folders a project works in, and who uses a worktree
//! (`workspace/WorkspaceFolders.ts`, `workspace/TaskFolders.ts`).

use std::path::Path;

use serde_json::{Value, json};
use talia_app::RpcError;
use talia_contracts::{OrchestrationV2GetShellSnapshotError, ProjectTrackedFolder, lit};
use talia_contracts_rpc::{
    OrchestrationV2GetWorktreeThreadIdsInput, WorkspaceFolder, WorkspaceFolderState,
    WorkspaceFoldersError, WorkspaceFoldersErrorOperation, WorkspaceListFoldersInput,
    WorkspaceListFoldersResult,
};
use talia_store::Store;

use crate::broadcaster::real_folder;
use crate::error::{self, VcsError};
use crate::feature::Services;
use crate::records;
use crate::rpc::encode;

/// Whether `folder` is one of `roots` or inside one.
fn is_within(folder: &str, roots: &[String]) -> bool {
    roots.iter().any(|root| Path::new(folder).starts_with(root))
}

/// The threads whose worktree is `path` or inside it, archived ones too
/// (`worktreeThreadIds`). Threads may name it through a symbolic link.
async fn threads_in(store: &Store, path: &str) -> talia_store::Result<Vec<String>> {
    let real = real_folder(path).await;
    let mut threads = Vec::new();
    for (thread, worktree) in records::worktrees(store).await? {
        if Path::new(&worktree).starts_with(path)
            || Path::new(&real_folder(&worktree).await).starts_with(&real)
        {
            threads.push(thread);
        }
    }
    Ok(threads)
}

impl Services {
    pub(crate) async fn worktree_thread_ids(
        &self,
        input: OrchestrationV2GetWorktreeThreadIdsInput,
    ) -> Result<Value, RpcError> {
        match threads_in(&self.store, &input.worktree_path).await {
            Ok(threads) => Ok(json!({ "threadIds": threads })),
            Err(cause) => Err(RpcError::Fail(encode(
                OrchestrationV2GetShellSnapshotError {
                    tag: lit::OrchestrationV2GetShellSnapshotError,
                    message: "Failed to load the worktree's threads".to_owned(),
                    cause: Some(Some(error::defect("TaskFolderError", cause))),
                },
            )?)),
        }
    }

    /// Refuses to remove a worktree that a project or a thread still uses.
    pub(crate) async fn refuse_used_worktree(&self, cwd: &str, path: &str) -> Result<(), VcsError> {
        let refused = |detail: &str| {
            VcsError::command("TaskFolders.remove", "git worktree remove", cwd, detail)
        };
        let target = talia_git::resolve_path(Path::new(cwd), path);
        let target = target.to_string_lossy().into_owned();
        let removed = [real_folder(&target).await, target.clone()];
        let projects = records::projects(&self.store).await.map_err(|error| {
            refused(&format!(
                "Could not check which projects use the worktree: {error}"
            ))
        })?;
        for project in projects.values() {
            let root = &project.workspace_root;
            if is_within(root, &removed) || is_within(&real_folder(root).await, &removed) {
                return Err(refused(&format!(
                    "The worktree is still used by the project \"{}\".",
                    project.title
                )));
            }
        }
        let threads = threads_in(&self.store, &target)
            .await
            .map_err(|error| refused(&format!("Could not list the threads' worktrees: {error}")))?;
        if threads.is_empty() {
            Ok(())
        } else {
            Err(refused("The worktree is still used by a thread."))
        }
    }

    /// The project's tracked folders with what is there now. Repositories
    /// inside the project folder that the project does not list are not looked
    /// for.
    pub(crate) async fn list_folders(
        &self,
        input: WorkspaceListFoldersInput,
    ) -> Result<Value, RpcError> {
        let refused = |detail: String| {
            let error = encode(WorkspaceFoldersError {
                tag: lit::WorkspaceFoldersError,
                operation: WorkspaceFoldersErrorOperation::List,
                detail,
            });
            error.map_or_else(|error| error, RpcError::Fail)
        };
        let id = input.project_id.as_str();
        let tracked = records::tracked_folders(&self.store, id)
            .await
            .map_err(|_| refused("Failed to read project.".to_owned()))?
            .ok_or_else(|| refused(format!("Project {id} was not found.")))?;
        let mut folders = Vec::new();
        for folder in tracked {
            folders.push(self.classified(folder).await);
        }
        encode(WorkspaceListFoldersResult { folders })
    }

    async fn classified(&self, folder: ProjectTrackedFolder) -> WorkspaceFolder {
        let path = Path::new(folder.path.as_str());
        let exists = async |path: &Path| tokio::fs::try_exists(path).await.unwrap_or(false);
        let state = if exists(&path.join(".git")).await {
            WorkspaceFolderState::Git
        } else if exists(path).await {
            WorkspaceFolderState::Plain
        } else {
            WorkspaceFolderState::Missing
        };
        let empty = state == WorkspaceFolderState::Git
            && self
                .workflow
                .git
                .has_no_commits(path)
                .await
                .unwrap_or(false);
        WorkspaceFolder {
            state,
            name: folder.name,
            path: folder.path,
            discovered: folder.discovered,
            has_commits: empty.then_some(Some(false)),
        }
    }
}
