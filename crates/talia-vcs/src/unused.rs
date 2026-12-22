//! Folders among the server's worktrees that no thread has
//! (`reportOrphanWorktrees` in `storageCleanup.ts`). They are told to the user
//! and never removed: nothing here says whose they are.

use std::path::{Path, PathBuf};
use std::time::Duration;

use talia_kernel::{Cause, UnusedFolder, cause};

use crate::broadcaster::real_folder;
use crate::feature::Services;
use crate::measure::measure;
use crate::records;

/// A worktree is made before its thread has it.
const GRACE: Duration = Duration::from_secs(60 * 60);

/// Folders straight below, links left out, in the order of their names.
fn folders_in(parent: &Path) -> Vec<PathBuf> {
    let entries = std::fs::read_dir(parent).into_iter().flatten().flatten();
    let folders = entries.filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()));
    let mut folders: Vec<PathBuf> = folders.map(|entry| entry.path()).collect();
    folders.sort();
    folders
}

/// `<root>/<repository>/<branch>`, or a worktree straight below the root.
fn candidates(root: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for folder in folders_in(root) {
        if folder.join(".git").exists() {
            found.push(folder);
        } else {
            found.extend(folders_in(&folder));
        }
    }
    found
}

impl Services {
    pub(crate) async fn unused_folders(&self) -> Result<Vec<UnusedFolder>, Cause> {
        let mut used = Vec::new();
        for path in records::worktrees_ever(&self.store).await.map_err(cause)? {
            used.push(PathBuf::from(real_folder(&path).await));
            used.push(path.into());
        }
        for project in records::projects(&self.store)
            .await
            .map_err(cause)?
            .into_values()
        {
            used.push(real_folder(&project.workspace_root).await.into());
        }
        let mut unused = Vec::new();
        let now = Duration::from_millis(self.env.clock.now_millis().unsigned_abs());
        for root in self.own_worktree_roots().await {
            let listed = tokio::task::spawn_blocking(move || candidates(&root));
            for folder in listed.await.map_err(cause)? {
                let in_use = |it: &PathBuf| it.starts_with(&folder) || folder.starts_with(it);
                let modified = tokio::fs::metadata(&folder).await;
                let modified = modified.and_then(|found| found.modified()).ok();
                let age = modified
                    .and_then(|at| at.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|at| now.saturating_sub(at));
                if used.iter().any(in_use) || age.is_none_or(|age| age < GRACE) {
                    continue;
                }
                let measured = measure(&folder).await;
                let is_linked = tokio::fs::metadata(folder.join(".git")).await;
                let reason = if is_linked.is_ok_and(|git| git.is_file()) {
                    "No thread uses this worktree"
                } else {
                    "No thread uses this folder, and it isn't a git worktree"
                };
                unused.push(UnusedFolder {
                    path: folder.to_string_lossy().into_owned(),
                    reason: reason.to_owned(),
                    bytes: (measured.bytes > 0).then_some(measured.bytes),
                });
            }
        }
        Ok(unused)
    }
}
