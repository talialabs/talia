//! Removing the folder of a thread without a project (`cleanWorktrees` of
//! `storageCleanup.ts:1513-1548, 2069-2110`).
//!
//! No git knows what was in such a folder and nothing brings it back. Upstream
//! deletes it with its files when the user chose "keep when tracked files
//! changed"; here a folder with any file stays under every rule, as a new file
//! in a worktree does. What goes is an empty folder, or one with nothing but
//! `node_modules`. A live thread gets an empty one again with its next turn.

use std::path::{Path, PathBuf};

use talia_kernel::{UnneededWorktree, WorktreePlace, WorktreeRemoval};

use super::{Stop, failed, kept};
use crate::at_risk::occupied;
use crate::feature::Services;
use crate::measure::{Keep, measure};

const DEPENDENCIES: &str = "node_modules";

/// The first name in the folder that keeps it.
fn own_file(folder: &Path) -> std::io::Result<Option<String>> {
    for entry in std::fs::read_dir(folder)? {
        let entry = entry?;
        // A link of that name leads to somebody else's folder, but is only a link.
        if entry.file_name() != DEPENDENCIES || entry.file_type()?.is_file() {
            return Ok(Some(entry.file_name().to_string_lossy().into_owned()));
        }
    }
    Ok(None)
}

/// The dependencies, and then the folder only if nothing else is in it.
fn remove_folder(folder: &Path) -> std::io::Result<()> {
    let dependencies = folder.join(DEPENDENCIES);
    match std::fs::symlink_metadata(&dependencies) {
        Ok(found) if found.is_symlink() => std::fs::remove_file(&dependencies)?,
        // Follows no links.
        Ok(_) => std::fs::remove_dir_all(&dependencies)?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    std::fs::remove_dir(folder)
}

impl Services {
    /// The folder of all those folders, if it is really inside the server's home
    /// (`scratchFolderRoot`).
    pub(super) async fn scratch_root(&self) -> Option<PathBuf> {
        let home = self.worktrees.parent()?;
        let root = tokio::fs::canonicalize(home.join("scratch")).await.ok()?;
        let home = tokio::fs::canonicalize(home).await.ok()?;
        (root != home && root.starts_with(&home)).then_some(root)
    }

    /// Everything that keeps the folder, or how much removing it frees.
    async fn unneeded_scratch(&self, real: &Path, request: &UnneededWorktree) -> Result<u64, Stop> {
        self.users_of(real, request).await?;
        let folder = real.to_owned();
        let looked = tokio::task::spawn_blocking(move || own_file(&folder)).await;
        if let Some(file) = looked.map_err(failed)?.map_err(failed)? {
            return Err(Stop::Kept(format!("has local files ({file})")));
        }
        let measured = measure(real).await;
        match measured.keep {
            Some(Keep::Repository) => return Err(kept("contains a nested Git repository")),
            Some(Keep::NotInspected) => {
                return Err(kept("worktree could not be fully inspected"));
            }
            None => {}
        }
        match occupied(real).await {
            Some(reason) => Err(Stop::Kept(reason)),
            None => Ok(measured.bytes),
        }
    }

    pub(super) async fn remove_scratch(
        &self,
        real: PathBuf,
        request: &UnneededWorktree,
    ) -> Result<WorktreeRemoval, Stop> {
        self.unneeded_scratch(&real, request).await?;
        // That took its time. From here on no turn starts in it, and everything
        // is looked at again.
        let _lease = self.leases.undo(&request.path).await;
        let _one = self.restores.hold(Path::new(&request.path)).await;
        if let Some(reason) = (request.kept_since)().await {
            return Err(Stop::Kept(reason));
        }
        if self.place_of(&request.path).await != WorktreePlace::Scratch(real.clone()) {
            return Err(kept("folder moved since check"));
        }
        let bytes = self.unneeded_scratch(&real, request).await?;
        let removed = tokio::task::spawn_blocking(move || remove_folder(&real)).await;
        removed.map_err(failed)?.map_err(failed)?;
        tracing::info!(
            folder = request.path,
            "removed an empty folder of a thread without a project"
        );
        Ok(WorktreeRemoval::Removed {
            bytes: Some(bytes),
            shipped: None,
        })
    }
}
