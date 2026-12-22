//! The repositories found inside a project's folder are listed among the
//! folders it tracks (`ProjectService.syncFolders`), so that clients can offer
//! them: a worktree of each, for one.

use talia_contracts::{CommandId, ProjectTrackedFolder};

use crate::plan::{Command, Update};
use crate::rows::ProjectRow;
use crate::service::Projects;

/// How often at most a project's folder is looked through.
const SYNC_INTERVAL_MILLIS: i64 = 30_000;

impl Projects {
    /// Looks through the folder of a project that was read or changed, without
    /// keeping the caller.
    pub(crate) fn sync_folders_later(&self, row: &ProjectRow) {
        let Some(this) = self.this.upgrade() else {
            return;
        };
        if row.deleted_at.is_some() || !self.folder_sync_due(row) {
            return;
        }
        let row = row.clone();
        tokio::spawn(async move {
            if let Err(error) = this.sync_folders(row).await {
                tracing::warn!(%error, "could not list a project's repositories");
            }
        });
    }

    fn folder_sync_due(&self, row: &ProjectRow) -> bool {
        let now = self.now_millis();
        let mut due = self
            .folder_syncs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        // A moved project is looked through at once.
        let key = (row.project_id.clone(), row.workspace_root.clone());
        if due.get(&key).is_some_and(|at| *at > now) {
            return false;
        }
        due.insert(key, now + SYNC_INTERVAL_MILLIS);
        true
    }

    async fn sync_folders(&self, row: ProjectRow) -> Result<(), crate::ProjectError> {
        let root = row.workspace_root.as_str();
        let found = talia_vcs::project_folders(root, row.tracked_folders.clone()).await;
        if found == row.tracked_folders {
            return Ok(());
        }
        let id = row.project_id.as_str();
        let _project = self.project_locks.lock(id.to_owned()).await;
        // The row was read before the folder was looked through: an update
        // since then may have added or removed a folder.
        let Some(current) = self.row(id).await? else {
            return Ok(());
        };
        if current.deleted_at.is_some() || current.workspace_root != row.workspace_root {
            return Ok(());
        }
        let folders: Vec<ProjectTrackedFolder> =
            talia_vcs::project_folders(root, current.tracked_folders.clone()).await;
        if folders == current.tracked_folders {
            return Ok(());
        }
        let command = format!("project-folders:{id}:{}", self.now_millis());
        let Ok(command) = CommandId::new(command) else {
            return Ok(());
        };
        let update = Update {
            tracked_folders: Some(folders),
            ..Update::default()
        };
        self.commit(&command, id, Command::Update(Box::new(update)), None)
            .await
    }
}
