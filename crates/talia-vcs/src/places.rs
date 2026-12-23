//! Which folders a project works in, and who uses a worktree
//! (`workspace/WorkspaceFolders.ts`, `workspace/TaskFolders.ts`).

use std::path::Path;
use std::sync::Arc;

use serde_json::{Value, json};
use talia_app::RpcError;
use talia_contracts::{OrchestrationV2GetWorktreeThreadIdsInput, ProjectTrackedFolder, lit};
use talia_contracts_rpc::{
    WorkspaceFolder, WorkspaceFolderState, WorkspaceFoldersError, WorkspaceFoldersErrorOperation,
    WorkspaceListFoldersInput, WorkspaceListFoldersResult, WorkspaceScanFoldersInput,
};
use talia_kernel::ImportedWork;
use talia_store::Store;

use crate::at_risk::{program_to_wait_for, reason_to_keep};
use crate::broadcaster::real_folder;
use crate::error::VcsError;
use crate::feature::Services;
use crate::records;
use crate::rpc::encode;
use crate::scan::scan;
use crate::tasks::project_folders;

/// Whether `folder` is one of `roots` or inside one.
fn is_within(folder: &str, roots: &[String]) -> bool {
    roots.iter().any(|root| Path::new(folder).starts_with(root))
}

/// The threads whose worktree is `path` or inside it, archived ones too
/// (`worktreeThreadIds`). Threads may name it through a symbolic link.
pub(crate) async fn threads_in(store: &Store, path: &str) -> talia_store::Result<Vec<String>> {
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
    /// Why a folder that is to go must stay: a program works in it. What git does
    /// there for the server's next checkpoint is ended.
    pub(crate) async fn program_to_wait_for(&self, folder: &Path) -> Option<String> {
        if let Some(checkpoints) = self.checkpoints.get() {
            checkpoints.leave_folder(folder).await;
        }
        program_to_wait_for(self.env.clock.as_ref(), &self.processes, folder).await
    }

    /// Refuses to remove a worktree that a project, a thread, a program or
    /// another server still uses, or that has work which is nowhere else.
    pub(crate) async fn refuse_used_worktree(
        &self,
        cwd: &str,
        path: &str,
        force: bool,
    ) -> Result<(), VcsError> {
        let target = talia_git::resolve_path(Path::new(cwd), path);
        let target = target.to_string_lossy().into_owned();
        let real = real_folder(&target).await;
        self.refuse_shared_worktree(&target, &real).await?;
        self.refuse_bound_worktree(cwd, &target, &real).await?;
        let git = &self.workflow.git;
        let folder = Path::new(&real);
        let kept = match crate::half::still_made(git, folder).await {
            Some(reason) => Some(reason),
            None => self.program_to_wait_for(folder).await,
        };
        let kept = match kept {
            Some(reason) => Some(reason),
            None => reason_to_keep(git, folder, force).await,
        };
        if let Some(reason) = kept {
            return Err(VcsError::Kept(reason));
        }
        // That can take ten seconds and more, in which a project or thread may
        // have come to use it.
        self.refuse_bound_worktree(cwd, &target, &real).await
    }

    /// A task folder that something still uses: looked at before any of it
    /// is removed.
    pub(crate) async fn refuse_task_folder_in_use(
        &self,
        cwd: &str,
        folder: &crate::tasks::Folder,
    ) -> Result<(), VcsError> {
        let real = real_folder(&folder.root).await;
        self.refuse_shared_worktree(&folder.root, &real).await?;
        self.refuse_bound_worktree(cwd, &folder.root, &real).await
    }

    /// Of the server that the data was imported from, or of T3 Code.
    async fn refuse_shared_worktree(&self, target: &str, real: &str) -> Result<(), VcsError> {
        let names = [Path::new(real), Path::new(target)];
        let shared = |imported: &Arc<dyn ImportedWork>| {
            let mut folders = names.iter();
            folders.any(|folder| imported.has_folder(folder))
        };
        if self.imported.as_ref().is_some_and(shared) {
            return Err(VcsError::Kept(
                "The worktree is also used by the server that this data was imported from. \
                 Remove it there."
                    .to_owned(),
            ));
        }
        // What this server made in its own folder is its own, wherever that is.
        let mut own = self.own_worktree_roots().await.into_iter();
        if own.any(|own| Path::new(real).starts_with(own)) {
            return Ok(());
        }
        match self.neighbours.worktree_of_theirs(&names).await {
            Some(reason) => Err(VcsError::Kept(reason)),
            None => Ok(()),
        }
    }

    /// A project or a thread has it.
    async fn refuse_bound_worktree(
        &self,
        cwd: &str,
        target: &str,
        real: &str,
    ) -> Result<(), VcsError> {
        let refused = |detail: &str| {
            VcsError::command("TaskFolders.remove", "git worktree remove", cwd, detail)
        };
        let removed = [real.to_owned(), target.to_owned()];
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
        let threads = threads_in(&self.store, target)
            .await
            .map_err(|error| refused(&format!("Could not list the threads' worktrees: {error}")))?;
        if !threads.is_empty() {
            return Err(refused("The worktree is still used by a thread."));
        }
        Ok(())
    }

    /// Who uses a worktree, so that the app can ask whether it goes with its
    /// last thread.
    pub(crate) async fn worktree_thread_ids(
        &self,
        input: OrchestrationV2GetWorktreeThreadIdsInput,
    ) -> Result<Value, RpcError> {
        let threads = threads_in(&self.store, &input.worktree_path).await;
        let threads = threads.map_err(|error| {
            tracing::warn!(%error, "could not list the threads of a worktree");
            RpcError::Fail(json!({
                "_tag": "OrchestrationV2GetShellSnapshotError",
                "message": "Failed to load the worktree's threads",
            }))
        })?;
        Ok(json!({ "threadIds": threads }))
    }

    /// The repositories in a folder and what its `.code-workspace` file lists,
    /// which the settings of a project offer for tracking.
    pub(crate) async fn scan_folders(
        &self,
        input: WorkspaceScanFoldersInput,
    ) -> Result<Value, RpcError> {
        let folder = input.workspace_root.as_str();
        let folder = match folder.strip_prefix('~') {
            Some("") => self.home.clone(),
            Some(rest) if rest.starts_with(['/', '\\']) => self.home.join(&rest[1..]),
            _ => std::path::absolute(folder).unwrap_or_else(|_| folder.into()),
        };
        let root = talia_git::resolve_path(&folder, "");
        let scanned = tokio::task::spawn_blocking({
            let root = root.clone();
            move || scan(&root)
        });
        let Ok(Ok(found)) = scanned.await else {
            let error = encode(WorkspaceFoldersError {
                tag: lit::WorkspaceFoldersError,
                operation: WorkspaceFoldersErrorOperation::Scan,
                detail: format!("Could not read {}.", root.display()),
            })?;
            return Err(RpcError::Fail(error));
        };
        let folders = found.folders.iter().map(|folder| {
            json!({
                "path": folder.path.to_string_lossy(),
                "name": folder.name,
                "isGitRepository": folder.is_repository,
                "source": if folder.is_listed { "code-workspace" } else { "child" },
            })
        });
        Ok(json!({
            "workspaceRoot": found.root.to_string_lossy(),
            "isGitRepository": found.is_repository,
            "codeWorkspaceFile": found.workspace_file.map(|file| file.to_string_lossy().into_owned()),
            "folders": folders.collect::<Vec<_>>(),
        }))
    }

    /// The repositories found inside the project folder now, then the folders
    /// someone added, with what is there.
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
        let project = records::project(&self.store, id)
            .await
            .map_err(|_| refused("Failed to read project.".to_owned()))?;
        let tracked = match project {
            Some(project) => project_folders(&project.workspace_root, tracked).await,
            // A deleted project keeps what was added to it.
            None => tracked,
        };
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
