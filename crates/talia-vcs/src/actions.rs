//! What the git panel's actions (`talia-git-actions`) ask of the checkouts this
//! crate looks after.

use std::path::Path;
use std::sync::Mutex;

use async_trait::async_trait;
use talia_app::RpcError;
use talia_git::WorktreeSettings;
use talia_kernel::FolderLease;
use talia_model::{ProjectId, ThreadId};

use crate::feature::Shared;
use crate::guard;
use crate::launches::SetupOf;
use crate::records;

#[async_trait]
pub trait GitActionHost: Send + Sync {
    /// Holds the checkout whose top folder is `root` until the lease is dropped,
    /// to switch its branch: nobody else changes it and no turn starts there.
    async fn hold_checkout(&self, root: &str) -> FolderLease;

    /// The same for an action that commits or pushes: no branch switch or pull
    /// meanwhile, but turns may start.
    async fn hold_for_action(&self, root: &str) -> FolderLease;

    /// For the steps of an action that change files or the branch, while it holds
    /// [`Self::hold_for_action`]: no turn starts there either.
    async fn hold_local_changes(&self, root: &str) -> FolderLease;

    /// `assertCheckoutIdle`: refuses while a run works in the checkout of `cwd`.
    async fn assert_checkout_idle(&self, operation: &str, cwd: &str) -> Result<(), RpcError>;

    /// Why nothing may be staged, committed or pushed from `cwd`: git did not
    /// finish the worktree that it is in, so most of its files would count as
    /// deleted.
    async fn unfinished(&self, _cwd: &str) -> Option<String> {
        None
    }

    /// `refreshStatus`: reads the folder's status again and tells its followers.
    async fn refresh_status(&self, cwd: &str);

    /// `invalidateStatus`: what is remembered about the folder's status is read
    /// again when it is next asked for.
    async fn invalidate_status(&self, cwd: &str);

    /// How a new worktree of the project in `folder` is made.
    async fn worktree_settings(&self, folder: &str) -> WorktreeSettings;

    /// Starts the setup script of the project in `folder`, if it has one, for a
    /// thread that will work in `worktree` (`runForThread`). A failure is only
    /// logged: the worktree is there.
    async fn set_up_worktree(&self, thread: &ThreadId, folder: &str, worktree: &str);
}

#[async_trait]
impl GitActionHost for Shared {
    async fn hold_checkout(&self, root: &str) -> FolderLease {
        self.get().leases.checkout(root).await
    }

    async fn hold_for_action(&self, root: &str) -> FolderLease {
        self.get().leases.action(root).await
    }

    async fn hold_local_changes(&self, root: &str) -> FolderLease {
        self.get().leases.local_changes(root).await
    }

    async fn assert_checkout_idle(&self, operation: &str, cwd: &str) -> Result<(), RpcError> {
        let services = self.get();
        guard::assert_checkout_idle(&services.store, &services.workflow, operation, cwd)
            .await
            .map_err(RpcError::from)
    }

    async fn unfinished(&self, cwd: &str) -> Option<String> {
        self.get().unfinished_in(Path::new(cwd)).await
    }

    async fn refresh_status(&self, cwd: &str) {
        let services = self.get();
        // The refs moved under this crate's own handle on git.
        services.workflow.git.invalidate_refs(Path::new(cwd)).await;
        if let Err(error) = services.broadcaster.refresh_status(cwd, false).await {
            tracing::warn!(%error, "could not read the status again");
        }
    }
    async fn invalidate_status(&self, cwd: &str) {
        let workflow = &self.get().workflow;
        let folder = Path::new(cwd);
        workflow.git.invalidate_refs(folder).await;
        if let Err(error) = workflow.git.invalidate_status(folder).await {
            tracing::warn!(%error, "could not forget a status");
        }
        workflow.forget_pull_request(cwd);
    }

    async fn worktree_settings(&self, folder: &str) -> WorktreeSettings {
        self.get().worktree_settings(folder).await
    }

    async fn set_up_worktree(&self, thread: &ThreadId, folder: &str, worktree: &str) {
        let project = match records::project_at(&self.get().store, folder).await {
            Ok(Some(project)) => project,
            Ok(None) => {
                tracing::warn!("no project to set a worktree up for");
                return;
            }
            Err(error) => {
                tracing::warn!(%error, "could not read the project of a worktree");
                return;
            }
        };
        let Ok(project) = ProjectId::new(project.project_id) else {
            return;
        };
        let setup = SetupOf {
            services: self,
            thread,
            project: &project,
            worktree,
            asked_by: None,
            terminal: &Mutex::default(),
        };
        if let Err(error) = setup.start(None).await {
            tracing::warn!(%error, "the setup script of a worktree did not start");
        }
    }
}
