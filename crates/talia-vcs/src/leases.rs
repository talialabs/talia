//! Who may use a folder while somebody else changes it
//! (`workspace/workspaceLease.ts`).
//!
//! A lease is one or more claims, taken in this order and never the other way
//! round. In each, a claim that excludes others waits for all of them, and
//! those that do not exclude pass each other:
//!
//! 1. [`Claimed::Files`]: an undo excludes the turns that start in its folder, in
//!    one above it and in one below it.
//! 2. [`Claimed::Terminal`]: terminals in one folder open one after the other.
//! 3. [`Claimed::Folder`]: who removes, makes or rewrites the folder excludes all
//!    who use it.
//! 4. [`Claimed::Start`]: a turn that starts excludes changes of the checkout and
//!    terminals that open. A turn in several checkouts takes 3 and 4 of each, in
//!    the order of their paths.
//! 5. [`Claimed::Checkout`]: one git action, branch switch or pull at a time.
//!
//! The exception is a git action: it takes 5 for all its steps and then 4,
//! without excluding, for those that change files. A switch takes these two the
//! other way round. That cannot lock up only because a claim that excludes
//! nobody never waits behind one that still waits itself. So do not put a fair
//! lock here, such as tokio's.
//!
//! A lease ends when it is dropped, also when its holder fails or is stopped.
//! Who stops waiting leaves nothing behind.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use async_trait::async_trait;
use futures_util::StreamExt as _;
use talia_git::resolve_path;
use talia_kernel::{Cause, FolderLease, FolderLeases, cause};
use talia_model::ProjectId;
use tokio::sync::Notify;

use crate::broadcaster::real_folder;
use crate::feature::{Services, Shared};
use crate::records;
use crate::restore::real_location;
use crate::tasks::{project_folders, store};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Claimed {
    Files,
    Terminal,
    Folder,
    Start,
    Checkout,
}

#[derive(Debug)]
struct Claim {
    what: Claimed,
    /// A real path.
    folder: PathBuf,
    excludes: bool,
}

impl Claim {
    fn is_against(&self, other: &Self) -> bool {
        self.what == other.what
            && (self.excludes || other.excludes)
            && match self.what {
                Claimed::Files => {
                    self.folder.starts_with(&other.folder) || other.folder.starts_with(&self.folder)
                }
                _ => self.folder == other.folder,
            }
    }
}

#[derive(Debug, Default)]
struct Claims {
    held: Mutex<Vec<Arc<Claim>>>,
    /// How many wait.
    waiting: AtomicUsize,
    released: Notify,
}

impl Claims {
    fn held(&self) -> MutexGuard<'_, Vec<Arc<Claim>>> {
        self.held.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn try_add(&self, wanted: &Arc<Claim>) -> bool {
        let mut held = self.held();
        let is_free = !held.iter().any(|other| other.is_against(wanted));
        if is_free {
            held.push(Arc::clone(wanted));
        }
        is_free
    }
}

struct Held {
    of: Arc<Claims>,
    claim: Arc<Claim>,
}

impl Drop for Held {
    fn drop(&mut self) {
        self.of
            .held()
            .retain(|held| !Arc::ptr_eq(held, &self.claim));
        self.of.released.notify_waiters();
    }
}

struct Waits<'a>(&'a AtomicUsize);

impl<'a> Waits<'a> {
    fn of(claims: &'a Claims) -> Self {
        claims.waiting.fetch_add(1, Ordering::Relaxed);
        Self(&claims.waiting)
    }
}

impl Drop for Waits<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

#[derive(Debug, Default)]
pub struct Leases(Arc<Claims>);

/// The same place for every name of a folder, also of one that is gone and is
/// made again.
async fn real(folder: &str) -> PathBuf {
    real_location(&resolve_path(Path::new(folder), "")).await
}

impl Leases {
    /// How many wait for a folder now, for tests.
    #[must_use]
    pub fn waiting(&self) -> usize {
        self.0.waiting.load(Ordering::Relaxed)
    }

    async fn claim(&self, what: Claimed, folder: &Path, excludes: bool) -> Held {
        let claim = Arc::new(Claim {
            what,
            folder: folder.to_owned(),
            excludes,
        });
        let mut is_first_look = true;
        loop {
            let mut released = std::pin::pin!(self.0.released.notified());
            // Listening begins before the look, so no release falls in between.
            released.as_mut().enable();
            if self.0.try_add(&claim) {
                return Held {
                    of: Arc::clone(&self.0),
                    claim,
                };
            }
            if std::mem::take(&mut is_first_look) {
                let folder = claim.folder.display();
                match (what, excludes) {
                    (Claimed::Files, true) => {
                        tracing::info!(%folder, "an undo waits for a turn that starts in its folder");
                    }
                    (Claimed::Files, false) => {
                        tracing::info!(%folder, "a turn waits for an undo in its folder");
                    }
                    _ => tracing::debug!(?claim, "waits for others in a folder"),
                }
            }
            let _waits = Waits::of(&self.0);
            released.await;
        }
    }

    /// For who removes, makes or rewrites a folder (`withWorkspaceLease`).
    pub async fn folder(&self, folder: &Path) -> FolderLease {
        let folder = real(&folder.to_string_lossy()).await;
        FolderLease::new(self.claim(Claimed::Folder, &folder, true).await)
    }

    /// For a branch switch, a new branch or a pull (`withGitCheckoutLease`).
    /// `root` is the checkout's top folder. No turn starts while this waits for
    /// a push: it would start on the branch that is about to go.
    pub async fn checkout(&self, root: &str) -> FolderLease {
        let root = real(root).await;
        let folder = self.claim(Claimed::Folder, &root, false).await;
        let start = self.claim(Claimed::Start, &root, false).await;
        let checkout = self.claim(Claimed::Checkout, &root, true).await;
        FolderLease::new((checkout, start, folder))
    }

    /// For all steps of a git action (`withGitActionLease`): the branch and the
    /// folder stay. Turns may start, except during [`Self::local_changes`].
    pub async fn action(&self, root: &str) -> FolderLease {
        let root = real(root).await;
        let folder = self.claim(Claimed::Folder, &root, false).await;
        let checkout = self.claim(Claimed::Checkout, &root, true).await;
        FolderLease::new((checkout, folder))
    }

    /// For the steps of a git action that change files or the branch. The caller
    /// holds [`Self::action`].
    pub async fn local_changes(&self, root: &str) -> FolderLease {
        let root = real(root).await;
        FolderLease::new(self.claim(Claimed::Start, &root, false).await)
    }

    /// See [`FolderLeases::undo`].
    pub async fn undo(&self, worktree: &str, restores_files: bool) -> FolderLease {
        self.undo_with(worktree, &[], restores_files).await
    }

    /// [`Self::undo`] that also has the folders `others`.
    async fn undo_with(
        &self,
        worktree: &str,
        others: &[String],
        restores_files: bool,
    ) -> FolderLease {
        let worktree = real(worktree).await;
        let mut folders = vec![worktree.clone()];
        for other in others {
            folders.push(real(other).await);
        }
        // As a turn takes them, or the two could wait for each other.
        folders.sort();
        folders.dedup();
        let files = if restores_files {
            Some(self.claim(Claimed::Files, &worktree, true).await)
        } else {
            None
        };
        let mut held = Vec::new();
        for folder in folders {
            held.push(self.claim(Claimed::Folder, &folder, true).await);
        }
        FolderLease::new((held, files))
    }

    /// See [`FolderLeases::start_turn`]. The thread works in `folder`; `checkouts`
    /// are the top folders of all it may change.
    pub async fn start_turn(&self, folder: &str, checkouts: &[String]) -> FolderLease {
        let files = self.claim(Claimed::Files, &real(folder).await, false).await;
        // Two names can lead to one checkout, and two projects can list the same
        // ones in another order.
        let mut roots = Vec::new();
        for checkout in checkouts {
            roots.push(real(checkout).await);
        }
        roots.sort();
        roots.dedup();
        let mut held = Vec::new();
        for root in roots {
            held.push(self.claim(Claimed::Folder, &root, false).await);
            held.push(self.claim(Claimed::Start, &root, true).await);
        }
        FolderLease::new((held, files))
    }

    /// See [`FolderLeases::open_terminal`].
    pub async fn open_terminal(&self, folder: &str) -> FolderLease {
        let folder = real(folder).await;
        let terminal = self.claim(Claimed::Terminal, &folder, true).await;
        let used = self.claim(Claimed::Folder, &folder, false).await;
        let start = self.claim(Claimed::Start, &folder, false).await;
        FolderLease::new((start, used, terminal))
    }
}

impl Services {
    /// The checkouts of the task folder that `worktree` is in, which an undo
    /// makes again and puts back too. Upstream keeps only the thread's own folder.
    async fn others_of_task(&self, worktree: &str) -> Vec<String> {
        let Some(folder) = self.task_over(worktree).await else {
            return Vec::new();
        };
        // Also what somebody checked out there since. When that cannot be read, the
        // undo ends before it changes a file.
        let reached = self.folders_of_thread(&folder.project_id, Some(worktree));
        let reached = reached.await.map(|it| it.folders).unwrap_or_default();
        let reached = reached.into_iter().filter(|it| it.is_git_repository);
        let repositories = folder.repositories.into_iter().map(|it| it.worktree_path);
        std::iter::once(folder.project_path)
            .chain(repositories)
            .chain(reached.map(|it| it.path))
            .collect()
    }

    /// The folder of a thread, and the top folders of everything it can change
    /// there. `None` without a worktree and without such a project.
    async fn checkouts(
        &self,
        project_id: &str,
        worktree: Option<&str>,
    ) -> Result<Option<(String, Vec<String>)>, Cause> {
        let Some(worktree) = worktree else {
            return self.project_checkouts(project_id).await.map_err(cause);
        };
        let mut checkouts = vec![worktree.to_owned()];
        // A thread can be bound to a folder inside its checkout.
        checkouts.extend(self.workflow.root(worktree).await);
        // In a task folder also the others, which upstream leaves out.
        for path in [worktree, &real_folder(worktree).await] {
            let folder = store::find_containing(&self.store, path).await;
            if let Some(folder) = folder.map_err(cause)? {
                checkouts.push(folder.project_path);
                checkouts.extend(folder.repositories.into_iter().map(|it| it.worktree_path));
                break;
            }
        }
        Ok(Some((worktree.to_owned(), checkouts)))
    }

    /// A project's folder, and the top folders of everything a thread there can
    /// change: the project's checkout and those it lists (`sharedCheckoutRoots`).
    /// `None` without such a project.
    async fn project_checkouts(
        &self,
        project_id: &str,
    ) -> talia_store::Result<Option<(String, Vec<String>)>> {
        let Some(root) = records::folder_of_project(&self.store, project_id).await? else {
            return Ok(None);
        };
        let tracked = records::tracked_folders(&self.store, project_id).await?;
        let folders = project_folders(&root, tracked.unwrap_or_default()).await;
        let folders = std::iter::once(root.clone())
            .chain(folders.into_iter().map(|folder| folder.path.to_string()));
        let roots = folders.map(|folder| async move {
            let root = self.workflow.root(&folder).await;
            root.unwrap_or(folder)
        });
        let roots = futures_util::stream::iter(roots).buffered(8);
        Ok(Some((root, roots.collect().await)))
    }
}

#[async_trait]
impl FolderLeases for Shared {
    async fn undo(&self, worktree: &str, restores_files: bool) -> FolderLease {
        let services = self.get();
        let mut others = services.others_of_task(worktree).await;
        loop {
            let leases = &services.leases;
            let lease = leases.undo_with(worktree, &others, restores_files).await;
            // The task can have got a repository while this waited.
            let now = services.others_of_task(worktree).await;
            if now == others {
                return lease;
            }
            others = now;
        }
    }

    async fn start_turn(
        &self,
        project_id: &ProjectId,
        worktree: Option<&str>,
    ) -> Result<FolderLease, Cause> {
        let (services, id) = (self.get(), project_id.as_str());
        let mut found = services.checkouts(id, worktree).await?;
        loop {
            let Some((folder, checkouts)) = &found else {
                // The start says itself that it has no folder.
                return Ok(FolderLease::new(()));
            };
            let lease = services.leases.start_turn(folder, checkouts).await;
            // The project can have moved or got folders while this waited.
            let now = services.checkouts(id, worktree).await?;
            if now == found {
                return Ok(lease);
            }
            found = now;
        }
    }

    async fn open_terminal(&self, folder: &str) -> FolderLease {
        self.get().leases.open_terminal(folder).await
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

    struct Place {
        _folder: tempfile::TempDir,
        root: PathBuf,
        leases: Leases,
    }

    impl Place {
        /// `link` leads to `real`, which has `tree`.
        fn new() -> Self {
            let folder = tempfile::tempdir().unwrap();
            let root = folder.path().canonicalize().unwrap();
            std::fs::create_dir_all(root.join("real/tree")).unwrap();
            std::os::unix::fs::symlink(root.join("real"), root.join("link")).unwrap();
            Self {
                _folder: folder,
                root,
                leases: Leases::default(),
            }
        }

        fn at(&self, name: &str) -> String {
            self.root.join(name).to_str().unwrap().to_owned()
        }

        async fn turn(&self, name: &str) -> FolderLease {
            let folder = self.at(name);
            let checkouts = std::slice::from_ref(&folder);
            self.leases.start_turn(&folder, checkouts).await
        }

        async fn turn_in(&self, names: &[&str]) -> FolderLease {
            let folders: Vec<_> = names.iter().map(|name| self.at(name)).collect();
            self.leases.start_turn(&folders[0], &folders).await
        }
    }

    #[tokio::test(start_paused = true)]
    async fn an_undo_and_the_turns_around_its_folder_wait_for_each_other() {
        let place = Place::new();
        let undo = place.leases.undo(&place.at("real/tree"), true).await;
        for name in [
            "real/tree",
            "real",
            "real/tree/inner",
            "link/tree",
            "link/other/../tree/not/there",
        ] {
            assert!(waits(place.turn(name)).await, "{name}");
        }
        assert!(waits(place.leases.undo(&place.at("link"), true)).await);
        // Not only a longer name.
        drop(place.turn("real/tree-2").await);
        drop(undo);

        let one = place.turn("real/tree").await;
        let two = place.turn("real/tree/inner").await;
        let folder = place.at("link/tree");
        let mut undo = std::pin::pin!(place.leases.undo(&folder, true));
        assert!(waits(undo.as_mut()).await);
        drop(one);
        assert!(waits(undo.as_mut()).await);
        drop(two);
        drop(undo.await);

        // The other checkouts of a task are taken too, whatever their order.
        let others = [place.at("real/other"), place.at("link")];
        let undo = place.leases.undo_with(&folder, &others, false).await;
        assert!(waits(place.leases.checkout(&place.at("real"))).await);
        assert!(waits(place.leases.action(&place.at("link/other"))).await);
        assert!(waits(place.turn_in(&["real/tree-2", "real/other"])).await);
        drop(undo);

        // Without files only the folder itself is taken.
        let rewind = place.leases.undo(&folder, false).await;
        assert!(waits(place.turn("real/tree")).await);
        drop(place.turn("real").await);
        drop(place.turn("real/tree/inner").await);
        drop(rewind);
        assert!(place.leases.0.held().is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn who_waits_for_whom_in_one_checkout() {
        let place = Place::new();
        let (leases, at) = (&place.leases, place.at("real/tree"));
        let other_name = place.at("link/tree");

        let turn = place.turn("real/tree").await;
        assert!(waits(place.turn("link/tree")).await);
        assert!(waits(leases.checkout(&other_name)).await);
        assert!(waits(leases.open_terminal(&other_name)).await);
        assert!(waits(leases.folder(Path::new(&other_name))).await);
        // A push may begin, but no commit.
        let action = leases.action(&at).await;
        assert!(waits(leases.local_changes(&at)).await);
        drop(turn);

        // A turn may start during a push, but no switch, and once a switch waits
        // for the push no turn either.
        drop(place.turn("real/tree").await);
        let mut switch = std::pin::pin!(leases.checkout(&other_name));
        assert!(waits(switch.as_mut()).await);
        assert!(waits(place.turn("real/tree")).await);
        assert!(waits(leases.folder(Path::new(&at))).await);
        drop(leases.open_terminal(&at).await);
        drop(action);
        let switch = switch.await;
        assert!(waits(leases.action(&at)).await);
        drop(switch);

        let removal = leases.folder(Path::new(&at)).await;
        assert!(waits(place.turn("real/tree")).await);
        assert!(waits(leases.open_terminal(&at)).await);
        assert!(waits(leases.checkout(&at)).await);
        assert!(waits(leases.undo(&at, true)).await);
        assert!(waits(leases.undo(&at, false)).await);
        drop(removal);
        assert!(leases.0.held().is_empty());
    }

    /// The action has the checkout and wants to commit, the switch has already
    /// kept turns away and wants the checkout, and a turn waits for both. With a
    /// fair lock the commit would wait behind the turn, and nothing ever ended.
    #[tokio::test(start_paused = true)]
    async fn an_action_that_goes_on_to_commit_passes_a_turn_that_waits_for_a_switch() {
        let place = Place::new();
        let at = place.at("real/tree");
        let action = place.leases.action(&at).await;
        let mut switch = std::pin::pin!(place.leases.checkout(&at));
        assert!(waits(switch.as_mut()).await);
        let mut turn = std::pin::pin!(place.turn("real/tree"));
        assert!(waits(turn.as_mut()).await);
        drop(place.leases.local_changes(&at).await);
        drop(action);
        drop(switch.await);
        drop(turn.await);
        assert!(place.leases.0.held().is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn turns_in_the_same_checkouts_listed_in_another_order_and_twice() {
        static LISTED: [[&str; 3]; 2] = [
            ["real/tree", "real", "link"],
            ["real", "link/tree", "real/tree"],
        ];
        let place = Arc::new(Place::new());
        let turns = LISTED.iter().cycle().take(20).map(|names| {
            let place = Arc::clone(&place);
            tokio::spawn(async move {
                let lease = place.turn_in(names).await;
                tokio::task::yield_now().await;
                drop(lease);
            })
        });
        for turn in turns.collect::<Vec<_>>() {
            turn.await.unwrap();
        }
        // One that is given up between its checkouts gives back what it has.
        let removal = place.leases.folder(Path::new(&place.at("real/tree"))).await;
        assert!(waits(place.turn_in(&["real", "real/tree"])).await);
        drop(place.turn("real").await);
        drop(removal);
        assert!(place.leases.0.held().is_empty());
    }
}
