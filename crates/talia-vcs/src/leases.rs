//! Who may use a folder while somebody else changes it
//! (`workspace/workspaceLease.ts`).
//!
//! - A reservation keeps an undo of files apart from the turns that start in the
//!   same folder, in one above it or in one below it.
//! - A checkout lease is for those who move a checkout's `HEAD`: one switch, new
//!   branch or pull at a time.
//!
//! A lease ends when it is dropped, also when its holder fails or is stopped.
//! Who stops waiting leaves nothing behind.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use async_trait::async_trait;
use talia_git::resolve_path;
use talia_kernel::{FolderLease, FolderLeases};
use talia_model::ProjectId;
use tokio::sync::{Notify, OwnedMutexGuard};

use crate::feature::Shared;
use crate::locks::Locks;
use crate::records;
use crate::restore::real_location;

#[derive(Debug, Default)]
pub struct Leases {
    checkouts: Locks,
    reservations: Arc<Reservations>,
}

/// Held for as long as the checkout may move.
pub type CheckoutLease = OwnedMutexGuard<()>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Purpose {
    Undo,
    TurnStart,
}

#[derive(Debug)]
struct Reserved {
    folder: PathBuf,
    purpose: Purpose,
}

impl Reserved {
    /// Turns that start never wait for each other here.
    fn excludes(&self, other: &Self) -> bool {
        (self.purpose == Purpose::Undo || other.purpose == Purpose::Undo)
            && (self.folder.starts_with(&other.folder) || other.folder.starts_with(&self.folder))
    }
}

#[derive(Debug, Default)]
struct Reservations {
    held: Mutex<Vec<Arc<Reserved>>>,
    released: Notify,
}

impl Reservations {
    fn held(&self) -> MutexGuard<'_, Vec<Arc<Reserved>>> {
        self.held.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn try_add(&self, wanted: &Arc<Reserved>) -> bool {
        let mut held = self.held();
        let is_free = !held.iter().any(|other| other.excludes(wanted));
        if is_free {
            held.push(Arc::clone(wanted));
        }
        is_free
    }

    async fn reserve(self: &Arc<Self>, folder: &str, purpose: Purpose) -> Reservation {
        // A worktree that is gone is made again inside the reservation, so its
        // name must lead to the same place before and after.
        let folder = real_location(&resolve_path(Path::new(folder), "")).await;
        let wanted = Arc::new(Reserved { folder, purpose });
        let mut is_first_look = true;
        loop {
            let mut released = std::pin::pin!(self.released.notified());
            // Listening begins before the look, so no release falls in between.
            released.as_mut().enable();
            if self.try_add(&wanted) {
                return Reservation {
                    of: Arc::clone(self),
                    reserved: wanted,
                };
            }
            if std::mem::take(&mut is_first_look) {
                let waits = match purpose {
                    Purpose::Undo => "an undo waits for a turn that starts in its folder",
                    Purpose::TurnStart => "a turn waits for an undo in its folder",
                };
                tracing::info!(folder = %wanted.folder.display(), "{waits}");
            }
            released.await;
        }
    }
}

struct Reservation {
    of: Arc<Reservations>,
    reserved: Arc<Reserved>,
}

impl Drop for Reservation {
    fn drop(&mut self) {
        self.of
            .held()
            .retain(|held| !Arc::ptr_eq(held, &self.reserved));
        self.of.released.notify_waiters();
    }
}

impl Leases {
    /// `root` is the real path of the checkout's top folder.
    pub async fn checkout(&self, root: &str) -> CheckoutLease {
        self.checkouts.lock(root).await
    }

    /// See [`FolderLeases::undo`].
    pub async fn undo(&self, worktree: &str) -> FolderLease {
        FolderLease::new(self.reservations.reserve(worktree, Purpose::Undo).await)
    }

    /// See [`FolderLeases::start_turn`]; `folder` is where the thread works.
    pub async fn start_turn(&self, folder: &str) -> FolderLease {
        let reserved = self.reservations.reserve(folder, Purpose::TurnStart);
        FolderLease::new(reserved.await)
    }
}

#[async_trait]
impl FolderLeases for Shared {
    async fn undo(&self, worktree: &str) -> FolderLease {
        self.get().leases.undo(worktree).await
    }

    async fn start_turn(&self, project_id: &ProjectId, worktree: Option<&str>) -> FolderLease {
        let services = self.get();
        let folder = match worktree {
            Some(worktree) => Some(worktree.to_owned()),
            None => match records::folder_of_project(&services.store, project_id.as_str()).await {
                Ok(folder) => folder,
                Err(error) => {
                    tracing::warn!(%error, project = %project_id, "could not read the folder of a project");
                    None
                }
            },
        };
        match folder {
            Some(folder) => services.leases.start_turn(&folder).await,
            // The start says itself that it has no folder.
            None => FolderLease::new(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Paused, the time passes only once nothing else can happen.
    async fn waits<T>(work: impl Future<Output = T>) -> bool {
        let limit = std::time::Duration::from_secs(1);
        tokio::time::timeout(limit, work).await.is_err()
    }

    #[tokio::test(start_paused = true)]
    async fn an_undo_and_the_turns_around_its_folder_wait_for_each_other() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path().canonicalize().unwrap();
        std::fs::create_dir_all(root.join("real/tree")).unwrap();
        std::os::unix::fs::symlink(root.join("real"), root.join("link")).unwrap();
        let at = |name: &str| root.join(name).to_str().unwrap().to_owned();
        let leases = Leases::default();

        let undo = leases.undo(&at("real/tree")).await;
        for name in [
            "real/tree",
            "real",
            "real/tree/inner",
            "link/tree",
            "link/other/../tree/not/there",
        ] {
            assert!(waits(leases.start_turn(&at(name))).await, "{name}");
        }
        assert!(waits(leases.undo(&at("link"))).await);
        // Not only a longer name.
        drop(leases.start_turn(&at("real/tree-2")).await);
        drop(undo);

        let one = leases.start_turn(&at("real/tree")).await;
        let two = leases.start_turn(&at("real/tree")).await;
        let folder = at("link/tree");
        let mut undo = std::pin::pin!(leases.undo(&folder));
        assert!(waits(undo.as_mut()).await);
        drop(one);
        assert!(waits(undo.as_mut()).await);
        drop(two);
        let undo = undo.await;
        assert_eq!(leases.reservations.held().len(), 1);
        drop(undo);
        assert!(leases.reservations.held().is_empty());
    }
}
