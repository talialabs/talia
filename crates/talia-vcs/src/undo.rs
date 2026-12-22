//! Makes the worktree of a thread again for an undo
//! (`CheckpointRollbackService.ts:283-375,460-475`). Unlike the start of a
//! turn, an undo that puts files back also replaces a folder that a failed
//! removal left with files in it.
//!
//! As in upstream the project's setup does not run there, and a branch that is
//! gone is not made anew.

use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use talia_git::{GitDriver, NewWorktree, WorktreeSettings};
use talia_kernel::{Cause, FolderLease, MissingWorktree, ReplacedFolder, cause};
use talia_model::Thread;
use tokio_util::sync::CancellationToken;

use crate::feature::{Services, Shared};

/// A folder with files, moved away for a new checkout of the worktree.
struct Replaced {
    folder: Arc<Aside>,
    step: Step,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Step {
    /// All of it is aside.
    Aside,
    /// Not all that the new checkout lacks was moved there.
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

impl Aside {
    /// Where the folder is meanwhile.
    fn folder(&self) -> PathBuf {
        self.aside.join("folder")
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
        let missing = if !there(worktree.to_owned()).await {
            MissingWorktree::Gone
        } else if restores_files && !there(worktree.join(".git")).await {
            MissingWorktree::Leftover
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
        let Some(project) = self.project(&thread.project_id).await else {
            return Ok(None);
        };
        tracing::warn!(thread = %thread.id, worktree = %path, %branch, ?missing, "recreating the worktree of an undo");
        let replaced = match missing {
            MissingWorktree::Gone => None,
            MissingWorktree::Leftover => {
                let worktree = PathBuf::from(path.as_str());
                let random = self.env.uuids.v4();
                let random: String = random.chars().take(8).collect();
                let folder = Aside {
                    aside: worktree.with_file_name(format!(".replaced-{random}")),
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
        let cwd = Path::new(&project.workspace_root);
        let settings = WorktreeSettings {
            // Putting files back needs the lock of the index.
            refresh_index_before_returning: true,
            ..self.worktree_settings(&project.workspace_root).await
        };
        let request = NewWorktree {
            cwd: cwd.to_owned(),
            ref_name: branch.to_string(),
            path: Some(path.to_string()),
            ..NewWorktree::default()
        };
        let made = async {
            git.prune_worktrees(cwd).await?;
            git.create_worktree(&request, &settings, None).await
        };
        // A folder that was set aside goes back when this fails.
        made.await.map(|_| replaced).map_err(cause)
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
