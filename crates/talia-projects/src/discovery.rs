//! The repositories found inside a project's folder are listed among the
//! folders it tracks (`ProjectService.syncFolders`), so that clients can offer
//! them: a worktree of each, for one. One folder is looked through at a time,
//! never the same one twice at once: a read of a slow disk can outlast the
//! interval below, and a list of projects asks for one look per project.

use std::collections::{HashMap, HashSet};

use talia_contracts::{CommandId, ProjectTrackedFolder};

use crate::plan::{Command, Update};
use crate::rows::ProjectRow;
use crate::service::Projects;

/// How often at most a project's folder is looked through.
const SYNC_INTERVAL_MILLIS: i64 = 30_000;

/// When each project's folder may be looked through again, and what is being
/// looked through.
#[derive(Default)]
pub(crate) struct FolderSyncs {
    due: std::sync::Mutex<HashMap<(String, String), i64>>,
    scanning: std::sync::Mutex<HashSet<String>>,
    one: tokio::sync::Mutex<()>,
}

fn locked<T>(mutex: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Its folder is no longer being looked through when this drops.
struct Scanning<'a> {
    syncs: &'a FolderSyncs,
    root: String,
}

impl Drop for Scanning<'_> {
    fn drop(&mut self) {
        locked(&self.syncs.scanning).remove(&self.root);
    }
}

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

    /// Claims the folder for one look, unless one is running or it is not yet
    /// time again.
    fn folder_sync_due(&self, row: &ProjectRow) -> bool {
        let now = self.now_millis();
        let mut due = locked(&self.folder_syncs.due);
        // A moved project is looked through at once.
        let key = (row.project_id.clone(), row.workspace_root.clone());
        if due.get(&key).is_some_and(|at| *at > now)
            || !locked(&self.folder_syncs.scanning).insert(row.workspace_root.clone())
        {
            return false;
        }
        due.insert(key, now + SYNC_INTERVAL_MILLIS);
        true
    }

    async fn sync_folders(&self, row: ProjectRow) -> Result<(), crate::ProjectError> {
        let claim = Scanning {
            syncs: &self.folder_syncs,
            root: row.workspace_root.clone(),
        };
        let found = {
            let _one = self.folder_syncs.one.lock().await;
            talia_vcs::discover_folders(&row.workspace_root).await
        };
        drop(claim);
        let merged = |stored| talia_vcs::merge_project_folders(found.clone(), stored);
        if merged(row.tracked_folders.clone()) == row.tracked_folders {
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
        let folders: Vec<ProjectTrackedFolder> = merged(current.tracked_folders.clone());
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
