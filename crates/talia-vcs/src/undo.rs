//! Makes the worktree of a thread again for an undo
//! (`CheckpointRollbackService.ts:283-375,460-475`). Unlike the start of a
//! turn, an undo that puts files back also replaces a folder that a failed
//! removal left with files in it.
//!
//! As in upstream the project's setup does not run there, and a branch that is
//! gone is not made anew. In the folder of a task every checkout that is gone is
//! made again, and one that something else is in the place of ends the undo.

use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use talia_git::{GitDriver, NewWorktree, WorktreeSettings};
use talia_kernel::{Cause, FolderLease, MissingWorktree, ReplacedFolder, cause};
use talia_model::Thread;
use tokio_util::sync::CancellationToken;

use crate::feature::{Services, Shared};
use crate::restore_tasks::Again;

/// At most as many random characters end the name of a folder set aside.
const RANDOM: usize = 8;
/// What was set aside, within that folder.
const FOLDER: &str = "folder";

/// A folder with files, moved away for a new checkout of the worktree.
struct Replaced {
    folder: Arc<Aside>,
    step: Step,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Step {
    /// All of it is aside.
    Aside,
    /// Not all that the new checkout lacks was moved there, or an earlier undo
    /// made that checkout and it may have been worked in since.
    Partly,
    Merged,
    Discarded,
}

struct Aside {
    worktree: PathBuf,
    /// Beside the worktree, so that the moves stay on one filesystem.
    aside: PathBuf,
    /// Until the folder is where it belongs.
    _lease: Option<Arc<FolderLease>>,
}

/// What the names of the folders that hold `worktree` set aside start with; random
/// letters and digits follow. A dash there makes it another worktree's folder.
fn aside_prefix(worktree: &Path) -> String {
    let name = worktree.file_name().unwrap_or_default();
    format!(".replaced-{}-", name.to_string_lossy())
}

/// A folder that an earlier undo of this worktree set aside and could not finish
/// with, as when the server was killed.
fn earlier_aside(worktree: &Path) -> Option<PathBuf> {
    let prefix = aside_prefix(worktree);
    let beside = std::fs::read_dir(worktree.parent()?).ok()?.flatten();
    let is_random = |text: &str| !text.contains('-');
    let is_its = |entry: &std::fs::DirEntry| {
        let name = entry.file_name();
        let random = name.to_str().and_then(|name| name.strip_prefix(&prefix));
        random.is_some_and(is_random) && entry.path().join(FOLDER).is_dir()
    };
    beside.filter(is_its).map(|entry| entry.path()).min()
}

/// What [`earlier_aside`] finds, for the undo that has the folder now.
async fn take_up(worktree: &Path, step: Step, lease: Option<Arc<FolderLease>>) -> Option<Replaced> {
    let aside = find_earlier_aside(worktree).await?;
    tracing::warn!(set_aside = %aside.display(), "an undo takes up a folder that an earlier one set aside");
    let folder = Arc::new(Aside {
        worktree: worktree.to_owned(),
        aside,
        _lease: lease,
    });
    Some(Replaced { folder, step })
}

async fn find_earlier_aside(worktree: &Path) -> Option<PathBuf> {
    let worktree = worktree.to_owned();
    let found = tokio::task::spawn_blocking(move || earlier_aside(&worktree)).await;
    found.ok().flatten()
}

impl Aside {
    /// Where the folder is meanwhile.
    fn folder(&self) -> PathBuf {
        self.aside.join(FOLDER)
    }

    fn set(&self) -> io::Result<()> {
        std::fs::create_dir(&self.aside)?;
        std::fs::rename(&self.worktree, self.folder()).inspect_err(|_| {
            // Empty, so nothing is lost with it.
            let _ = std::fs::remove_dir(&self.aside);
        })
    }

    fn put_back(&self) -> io::Result<()> {
        let folder = self.folder();
        // What is removed next is only the new checkout.
        std::fs::symlink_metadata(&folder)?;
        match std::fs::remove_dir_all(&self.worktree) {
            Err(error) if error.kind() != ErrorKind::NotFound => return Err(error),
            _ => {}
        }
        std::fs::rename(&folder, &self.worktree)?;
        std::fs::remove_dir(&self.aside)
    }

    fn merge(&self) -> io::Result<()> {
        move_missing(&self.folder(), &self.worktree)
    }

    fn discard(&self) -> io::Result<()> {
        std::fs::remove_dir_all(&self.aside)
    }

    /// Whether `work` was done. A failure loses nothing.
    fn has(&self, work: fn(&Self) -> io::Result<()>) -> bool {
        let done = work(self);
        if let Err(error) = &done {
            self.warn(Some(error));
        }
        done.is_ok()
    }

    fn warn(&self, error: Option<&io::Error>) {
        tracing::warn!(
            error = error.map(tracing::field::display),
            worktree = %self.worktree.display(),
            set_aside = %self.folder().display(),
            "an undo left a worktree folder set aside"
        );
    }
}

/// Moves what `to` does not have. What it has stays as it is there.
fn move_missing(from: &Path, to: &Path) -> io::Result<()> {
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let (source, target) = (entry.path(), to.join(entry.file_name()));
        match std::fs::symlink_metadata(&target) {
            Err(error) if error.kind() == ErrorKind::NotFound => std::fs::rename(source, target)?,
            Err(error) => return Err(error),
            Ok(there) if there.is_dir() && entry.file_type()?.is_dir() => {
                move_missing(&source, &target)?;
            }
            Ok(_) => {}
        }
    }
    Ok(())
}

impl Replaced {
    /// Runs to its end even if nobody waits for it.
    async fn has(&self, work: fn(&Aside) -> io::Result<()>) -> bool {
        let folder = Arc::clone(&self.folder);
        let done = tokio::task::spawn_blocking(move || folder.has(work)).await;
        done.unwrap_or(false)
    }
}

#[async_trait]
impl ReplacedFolder for Replaced {
    async fn merge(&mut self) {
        self.step = Step::Partly;
        if self.has(Aside::merge).await {
            self.step = Step::Merged;
        }
    }

    async fn discard(mut self: Box<Self>) {
        if self.step == Step::Merged {
            self.step = Step::Discarded;
            self.has(Aside::discard).await;
        }
    }
}

impl Drop for Replaced {
    fn drop(&mut self) {
        match self.step {
            Step::Discarded => {}
            Step::Partly | Step::Merged => self.folder.warn(None),
            Step::Aside => {
                let folder = Arc::clone(&self.folder);
                match tokio::runtime::Handle::try_current() {
                    Ok(runtime) => {
                        runtime.spawn_blocking(move || folder.has(Aside::put_back));
                    }
                    Err(_) => {
                        folder.has(Aside::put_back);
                    }
                }
            }
        }
    }
}

impl Services {
    /// What is there instead of the worktree that the thread needs. `None` when
    /// it is there, or when this server would not have made it.
    pub(crate) async fn missing_for_undo(
        &self,
        thread: &Thread,
        restores_files: bool,
    ) -> Option<MissingWorktree> {
        let (Some(path), Some(_)) = (&thread.worktree_path, &thread.branch) else {
            return None;
        };
        let worktree = Path::new(path.as_str());
        // In doubt it is there.
        let there =
            |path: PathBuf| async move { tokio::fs::try_exists(path).await.unwrap_or(true) };
        if let Some(folder) = self.task_over(path.as_str()).await {
            // What is gone, and whether another checkout is in its place, is seen
            // when it is made again.
            let is_its = self.is_managed_worktree(&folder.root).await;
            let is_own_gone = folder.project_is_worktree && !there(worktree.join(".git")).await;
            return is_its.then_some(MissingWorktree::OfTask { is_own_gone });
        }
        let missing = if !there(worktree.to_owned()).await {
            MissingWorktree::Gone
        } else if restores_files && !there(worktree.join(".git")).await {
            MissingWorktree::Leftover
        } else if restores_files && find_earlier_aside(worktree).await.is_some() {
            MissingWorktree::SetAside
        } else {
            return None;
        };
        let is_its = !self.is_task_folder(path.as_str()).await
            && self.is_managed_worktree(path.as_str()).await
            && self.project(&thread.project_id).await.is_some();
        is_its.then_some(missing)
    }

    async fn check_out_for_undo(
        &self,
        thread: &Thread,
        missing: MissingWorktree,
        lease: Option<Arc<FolderLease>>,
        git: &GitDriver,
    ) -> Result<Option<Replaced>, Cause> {
        let (Some(path), Some(branch)) = (&thread.worktree_path, &thread.branch) else {
            return Ok(None);
        };
        if let MissingWorktree::OfTask { .. } = missing {
            if let Some(folder) = self.task_over(path.as_str()).await {
                let made = self.restore_checkouts(&folder, branch, git, Again::ForUndo);
                made.await.map_err(cause)?;
            }
            return Ok(None);
        }
        let Some(project) = self.project(&thread.project_id).await else {
            return Ok(None);
        };
        let worktree = PathBuf::from(path.as_str());
        let replaced = match missing {
            MissingWorktree::Gone | MissingWorktree::OfTask { .. } => {
                take_up(&worktree, Step::Aside, lease).await
            }
            MissingWorktree::SetAside => return Ok(take_up(&worktree, Step::Partly, lease).await),
            MissingWorktree::Leftover => {
                let random = self.env.uuids.v4();
                let random = random.chars().filter(|it| *it != '-');
                let random: String = random.take(RANDOM).collect();
                let name = aside_prefix(&worktree) + &random;
                let folder = Aside {
                    aside: worktree.with_file_name(name),
                    worktree,
                    _lease: lease,
                };
                let set = move || folder.set().map(|()| folder);
                let set = tokio::task::spawn_blocking(set).await.map_err(cause)?;
                Some(Replaced {
                    folder: Arc::new(set.map_err(cause)?),
                    step: Step::Aside,
                })
            }
        };
        tracing::warn!(thread = %thread.id, worktree = %path, %branch, ?missing, "recreating the worktree of an undo");
        let made = self.check_out_branch(&project.workspace_root, path, branch, git);
        // A folder that was set aside goes back when this fails.
        made.await.map(|()| replaced)
    }

    /// Checks `branch` of `repository` out at `worktree`, where nothing is.
    pub(crate) async fn check_out_branch(
        &self,
        repository: &str,
        worktree: &str,
        branch: &str,
        git: &GitDriver,
    ) -> Result<(), Cause> {
        let cwd = Path::new(repository);
        let settings = WorktreeSettings {
            // Putting files back needs the lock of the index.
            refresh_index_before_returning: true,
            ..self.worktree_settings(repository).await
        };
        let request = NewWorktree {
            cwd: cwd.to_owned(),
            ref_name: branch.to_owned(),
            path: Some(worktree.to_owned()),
            ..NewWorktree::default()
        };
        git.prune_worktrees(cwd).await.map_err(cause)?;
        let made = git.create_worktree(&request, &settings, None).await;
        made.map(drop).map_err(cause)
    }
}

impl Shared {
    /// A caller that goes away ends git; what was set aside goes back then too.
    pub(crate) async fn make_again(
        &self,
        thread: &Thread,
        missing: MissingWorktree,
        lease: Option<Arc<FolderLease>>,
    ) -> Result<Option<Box<dyn ReplacedFolder>>, Cause> {
        let (services, thread) = (self.clone(), thread.clone());
        let stop = CancellationToken::new();
        let _stopping = stop.clone().drop_guard();
        let made = tokio::spawn(async move {
            let services = services.get();
            let git = services.workflow.git.with_cancel(stop);
            // Also without a folder set aside the lease lasts until git is done.
            let _lease = lease.clone();
            services
                .check_out_for_undo(&thread, missing, lease, &git)
                .await
        });
        let replaced = made.await.map_err(cause)??;
        Ok(replaced.map(|replaced| Box::new(replaced) as Box<dyn ReplacedFolder>))
    }
}
