//! Removing a worktree that nobody asked to remove (`cleanWorktrees` of
//! `storageCleanup.ts` from where a worktree is due). All that can keep it is
//! checked here, twice: once before the slow walk through its files, and once
//! right before it goes.
//!
//! A worktree lies in the server's own folder for worktrees or in one that the
//! settings name or named before (`managedWorktreesDirectories`). Stricter than
//! upstream: in the latter only at `<repository>/<name>-<hash>`, as a server
//! names those it makes, because the user may have others there, and not if T3
//! Code on the same machine has that folder too. Nothing goes that the server uses which the data was
//! imported from, whose submodules have something of their own, or in which any program runs.

pub(crate) mod leftovers;
mod scratch;
mod shipped;
mod task;

use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use async_trait::async_trait;
use futures_util::FutureExt as _;
use futures_util::future::BoxFuture;
use serde_json::Value;
use talia_git::{
    CountToo, RemoveWorktree, Removing, Unasked, UnsavedWork, WorktreeState, is_home_in_worktree,
    is_own_worktree_name, resolve_path, worktrees_directory,
};
use talia_kernel::{
    Cause, FinishedRemoval, FolderInUse, UnneededWorktree, UnusedFolder, WorktreeCleanup,
    WorktreePlace, WorktreeRemoval, cause,
};
use talia_model::ThreadId;

use crate::at_risk::{Loss, occupied, what_would_be_lost_with_submodules};
use crate::broadcaster::real_folder;
use crate::feature::{Services, Shared};
use crate::measure::{Keep, measure_beside};
use crate::places::threads_in;
use crate::records;
use crate::restore::real_location;
use crate::tasks::store;

pub(crate) use shipped::Fetches;
pub(crate) use task::Unneeded;

const OUTSIDE: &str = "outside the managed worktree folder";
const CHANGED: &str = "repository or branch changed";

/// Why a removal ends before anything is removed.
pub(crate) enum Stop {
    Kept(String),
    Failed(String),
    NotShipped(Option<String>),
}

impl Stop {
    fn reason(&self) -> &str {
        match self {
            Self::Kept(reason) | Self::Failed(reason) => reason,
            Self::NotShipped(reason) => reason.as_deref().unwrap_or_default(),
        }
    }

    pub(crate) fn into_reason(self) -> String {
        self.reason().to_owned()
    }
}

/// A last look: an error is why it stays.
pub(crate) type MayGo<'a> = &'a (dyn Fn() -> BoxFuture<'a, Result<(), Stop>> + Send + Sync);

fn kept(reason: &str) -> Stop {
    Stop::Kept(reason.to_owned())
}

fn failed(error: impl std::fmt::Display) -> Stop {
    let error = error.to_string();
    Stop::Failed(error.lines().next().unwrap_or_default().to_owned())
}

/// The reason comes first: the app shows the operation and the folder beside it.
fn git_failed(error: talia_git::Error) -> Stop {
    match error {
        talia_git::Error::Git(error) => failed(error.detail),
        error => failed(error),
    }
}

/// What would be lost, in the words of upstream's report.
fn at_risk(loss: Loss) -> Stop {
    let reason = match loss {
        Loss::Unknown(error) => return git_failed(error),
        Loss::Folder(Keep::Repository) => "contains a nested Git repository",
        Loss::Folder(Keep::NotInspected) => "worktree could not be fully inspected",
        Loss::Work(UnsavedWork::IndexLocked) => return failed("Git index is locked"),
        Loss::Work(UnsavedWork::HalfDone) => CHANGED,
        Loss::Work(UnsavedWork::Changes { files: 1, .. }) => "has uncommitted changes (1 file)",
        Loss::Work(UnsavedWork::Changes { files, .. }) => {
            return Stop::Kept(format!("has uncommitted changes ({files} files)"));
        }
        Loss::Work(UnsavedWork::Commits(_)) => "has commits that are on no branch",
        Loss::Work(UnsavedWork::LeftBehind(_)) => {
            "has commits that are on no branch, only in `git reflog`"
        }
        Loss::Work(UnsavedWork::Unchecked(file)) => {
            return Stop::Kept(format!("has files that git status does not check ({file})"));
        }
        Loss::Submodule(reason, _) => return Stop::Kept(reason),
        Loss::Work(UnsavedWork::Submodule) => "has submodules",
        Loss::Work(UnsavedWork::InSubmodule(_)) => "submodule has local files",
    };
    kept(reason)
}

impl Services {
    async fn nobody_in(&self, folder: &Path) -> Result<(), Stop> {
        match occupied(&self.processes, folder).await {
            Some(reason) => Err(Stop::Kept(reason)),
            None => Ok(()),
        }
    }

    /// The folders for worktrees that are really inside the server's home.
    pub(crate) async fn own_worktree_roots(&self) -> Vec<PathBuf> {
        let home = match self.worktrees.parent() {
            Some(home) => tokio::fs::canonicalize(home).await.ok(),
            None => None,
        };
        let root = tokio::fs::canonicalize(&self.worktrees).await.ok();
        let inside = root.filter(|root| home.is_some_and(|home| root.starts_with(home)));
        inside.into_iter().collect()
    }

    /// The folder for worktrees of the server the data was imported from, as it is
    /// named and really.
    pub(crate) async fn imported_worktree_roots(&self) -> Vec<PathBuf> {
        let Some(home) = self.imported_home() else {
            return Vec::new();
        };
        let named = home.join("worktrees");
        let real = tokio::fs::canonicalize(&named).await.ok();
        real.into_iter().chain([named]).collect()
    }

    /// The folders for worktrees that the settings name or named before, as they
    /// are named and really.
    pub(crate) async fn named_worktree_roots(&self) -> Vec<PathBuf> {
        // Data in a worktree of the server's own code is a copy of real data,
        // whose settings lead to real worktrees.
        if self.worktrees.parent().is_none_or(is_home_in_worktree) {
            return Vec::new();
        }
        let earlier = self
            .settings
            .current()
            .previous_worktrees_directories
            .clone();
        let mut settings = self.worktree_settings("").await;
        let mut roots = Vec::new();
        roots.extend(worktrees_directory(&settings));
        for setting in earlier {
            settings.directory = setting.to_string();
            roots.extend(worktrees_directory(&settings));
        }
        let mut real = Vec::new();
        for root in roots.into_iter().filter(|root| *root != self.worktrees) {
            if let Ok(root) = tokio::fs::canonicalize(&root).await
                && root.parent().is_some()
                && !real.contains(&root)
            {
                real.push(root);
            }
        }
        real
    }

    async fn place_of(&self, worktree: &str) -> WorktreePlace {
        let off_limits = |reason: &str| WorktreePlace::OffLimits(reason.to_owned());
        let path = Path::new(worktree);
        if !path.is_absolute() {
            return off_limits(OUTSIDE);
        }
        let path = resolve_path(path, "");
        // Anything in the folder of a task in several repositories is that
        // folder's, also when the thread's own part of it is gone.
        match store::find_containing(&self.store, &path.to_string_lossy()).await {
            Err(_) => off_limits("worktree could not be fully inspected"),
            Ok(None) => self.place_on_disk(&path).await,
            Ok(Some(task)) => match self.place_on_disk(Path::new(&task.root)).await {
                WorktreePlace::Ours(root) => WorktreePlace::Task {
                    root,
                    worktree: real_location(&path).await,
                },
                WorktreePlace::Scratch(_) => off_limits(OUTSIDE),
                other => other,
            },
        }
    }

    async fn place_on_disk(&self, path: &Path) -> WorktreePlace {
        let off_limits = |reason: &str| WorktreePlace::OffLimits(reason.to_owned());
        match tokio::fs::symlink_metadata(path).await {
            Ok(found) if found.is_symlink() => return off_limits("worktree is a symbolic link"),
            Ok(found) if found.is_dir() => {}
            Ok(_) => return off_limits("not a linked worktree"),
            Err(error) => {
                use std::io::ErrorKind::{NotADirectory, NotFound};
                return match error.kind() {
                    NotFound | NotADirectory => WorktreePlace::Missing,
                    _ => off_limits("worktree could not be fully inspected"),
                };
            }
        }
        let Ok(real) = tokio::fs::canonicalize(path).await else {
            return off_limits("worktree could not be fully inspected");
        };
        let scratch = self.scratch_root().await;
        let is_scratch = scratch.is_some() && real.parent() == scratch.as_deref();
        if let Some(reason) = self.not_ours(path, &real, is_scratch).await {
            return off_limits(reason);
        }
        if is_scratch {
            WorktreePlace::Scratch(real)
        } else {
            WorktreePlace::Ours(real)
        }
    }

    /// Why nothing at the path, which really is `real`, is this server's to
    /// remove. Nothing needs to be there.
    async fn not_ours(&self, path: &Path, real: &Path, is_scratch: bool) -> Option<&'static str> {
        let roots = self.own_worktree_roots().await;
        let is_below = |root: &PathBuf| real != root && real.starts_with(root);
        if !is_scratch && !roots.iter().any(is_below) {
            let roots = self.named_worktree_roots().await;
            let is_made_there = |root: &PathBuf| {
                let below = real.strip_prefix(root);
                let name = real.file_name().and_then(|name| name.to_str());
                below.is_ok_and(|below| below.components().count() == 2)
                    && name.is_some_and(is_own_worktree_name)
            };
            if !roots.iter().any(is_made_there) {
                return Some(OUTSIDE);
            }
            if self
                .neighbours
                .worktree_of_theirs(&[path, real])
                .await
                .is_some()
            {
                return Some("in a folder that T3 Code may use too");
            }
        }
        let is_shared = self
            .imported
            .as_ref()
            .is_some_and(|imported| imported.has_folder(path) || imported.has_folder(real));
        is_shared.then_some("also used by the server that this data was imported from")
    }

    /// Projects, tasks and other than the `expected` threads that have the folder
    /// or one inside it.
    async fn users_of(
        &self,
        real: &Path,
        named_so: &str,
        expected: &[ThreadId],
    ) -> Result<(), Stop> {
        let projects = records::projects(&self.store).await.map_err(failed)?;
        for project in projects.values() {
            for folder in std::iter::once(&project.workspace_root).chain(&project.tracked_folders) {
                let named = Path::new(folder);
                if named.starts_with(named_so)
                    || named.starts_with(real)
                    || Path::new(&real_folder(folder).await).starts_with(real)
                {
                    return Err(kept("contains a project checkout"));
                }
            }
        }
        let threads = threads_in(&self.store, named_so).await.map_err(failed)?;
        let is_expected = |id: &String| expected.iter().any(|it| it.as_str() == id);
        if !threads.iter().all(is_expected) {
            return Err(kept("a thread uses it"));
        }
        Ok(())
    }

    /// The commit checked out in the worktree, if git sees nothing that keeps
    /// it.
    async fn clean_head(&self, real: &Path, request: &UnneededWorktree) -> Result<String, Stop> {
        let git = &self.workflow.git;
        let state = git.inspect_worktree(real, Some(&request.branch)).await;
        let head = match state.map_err(git_failed)? {
            WorktreeState::Keep(reason) => return Err(Stop::Kept(reason)),
            WorktreeState::Clean { head } => head,
        };
        // Asked for before the pull request and the walk through all files:
        // most worktrees stay for this.
        match git.unsaved_work(real).await.map_err(git_failed)? {
            // They are looked into with all files.
            None | Some(UnsavedWork::Submodule) => {}
            Some(work) => return Err(at_risk(Loss::Work(work))),
        }
        if request.keep_ignored_files
            && let Some(file) = git.ignored_file(real).await.map_err(git_failed)?
        {
            return Err(Stop::Kept(format!("has ignored files ({file})")));
        }
        Ok(head)
    }

    /// Whether the rules still want `real` gone and nobody works in any part of
    /// it, except for programs.
    async fn still_unneeded(
        &self,
        real: &Path,
        named_so: &str,
        request: &UnneededWorktree,
    ) -> Result<(), Stop> {
        if let Some(reason) = (request.kept_since)().await {
            return Err(Stop::Kept(reason));
        }
        self.users_of(real, named_so, &request.threads).await
    }

    /// The checks before a removal take their time, git's own too, and somebody
    /// may come meanwhile: `may_go` is asked right before the folder goes.
    pub(crate) async fn remove_unasked<'a>(
        &self,
        removal: &RemoveWorktree,
        submodules: Option<CountToo>,
        entry: &'a Value,
        may_go: MayGo<'a>,
    ) -> Result<(), Stop> {
        let folder = removal.path.as_path();
        let stopped = Mutex::new(None);
        let noted = Mutex::new(None);
        let (slot, note) = (&stopped, &noted);
        let last_look = |removing: Removing| {
            let looked = async move {
                if let Err(stop) = may_go().await {
                    let reason = stop.reason().to_owned();
                    *slot.lock().unwrap_or_else(PoisonError::into_inner) = Some(stop);
                    return Some(reason);
                }
                match self.note_removal(folder, &removing, entry).await {
                    Ok(()) => {
                        *note.lock().unwrap_or_else(PoisonError::into_inner) = Some(removing);
                    }
                    Err(error) => tracing::warn!(%error, "could not note a removal"),
                }
                None
            };
            looked.boxed()
        };
        let unasked = Unasked {
            submodules,
            last_look: &last_look,
        };
        let removed = self.workflow.git.remove_unasked(removal, unasked).await;
        let noted = noted.into_inner().unwrap_or_else(PoisonError::into_inner);
        if let Some(removing) = noted
            && let Err(error) = self.settle_note(&removing).await
        {
            tracing::warn!(%error, "could not settle the note of a removal");
        }
        let stopped = stopped.into_inner().unwrap_or_else(PoisonError::into_inner);
        match (removed, stopped) {
            (Ok(()), _) => Ok(()),
            (Err(_), Some(stop)) => Err(stop),
            (Err(error), None) => Err(git_failed(error)),
        }
    }

    /// A worktree of the last second still gets its index refreshed by this
    /// server. That git is nobody who works in it, and it has the index locked.
    async fn own_refresh_over(&self, real: &Path, named_so: &str) {
        let git = &self.workflow.git;
        git.index_refreshed(Path::new(named_so)).await;
        git.index_refreshed(real).await;
    }

    async fn remove_unneeded(&self, request: &UnneededWorktree) -> Result<WorktreeRemoval, Stop> {
        let real = match self.place_of(&request.path).await {
            WorktreePlace::Missing => return Ok(WorktreeRemoval::Missing),
            WorktreePlace::OffLimits(reason) => return Err(Stop::Kept(reason)),
            WorktreePlace::Scratch(real) if request.branch.is_empty() => {
                return self.remove_scratch(real, request).await;
            }
            WorktreePlace::Scratch(_) => return Err(kept(OUTSIDE)),
            WorktreePlace::Ours(_) if request.branch.is_empty() => {
                return Err(kept("thread has no branch"));
            }
            WorktreePlace::Task { .. } if request.branch.is_empty() => {
                return Err(kept("thread has no branch"));
            }
            WorktreePlace::Task { root, .. } => return self.remove_task(&root, request).await,
            WorktreePlace::Ours(real) => real,
        };
        self.users_of(&real, &request.path, &request.threads)
            .await?;
        self.own_refresh_over(&real, &request.path).await;
        let head = self.clean_head(&real, request).await?;
        let shipped = match request.only_if {
            Some(rule) => Some(self.shipped_by(&real, request, &head, rule).await?),
            None => None,
        };
        self.nobody_in(&real).await?;
        let git = &self.workflow.git;
        let count = CountToo {
            ignored: request.keep_ignored_files,
            // The undo of a thread that is still there may need them.
            snapshots: !request.threads.is_empty(),
            main_keeps: false,
        };
        let lost = async || what_would_be_lost_with_submodules(git, &real, count).await;
        lost().await.map_err(at_risk)?;

        // That took its time. From here on no turn starts in it, and everything
        // is looked at again.
        let _lease = self.leases.undo(&request.path, true).await;
        if let Some(reason) = (request.kept_since)().await {
            return Err(Stop::Kept(reason));
        }
        if self.place_of(&request.path).await != WorktreePlace::Ours(real.clone()) {
            return Err(kept("worktree moved since check"));
        }
        let now = self.clean_head(&real, request).await;
        let now = now.map_err(|stop| match stop {
            Stop::Kept(reason) if reason == CHANGED => Stop::Kept(format!("{CHANGED} since check")),
            other => other,
        })?;
        if now != head {
            return Err(kept("commit changed since check"));
        }
        let bytes = lost().await.map_err(at_risk)?;
        self.users_of(&real, &request.path, &request.threads)
            .await?;
        self.nobody_in(&real).await?;
        if request.dry_run {
            return Ok(WorktreeRemoval::WouldRemove { shipped });
        }
        // Without force git's own checks come once more.
        let removal = RemoveWorktree {
            cwd: request.project_root.clone().into(),
            path: real.clone(),
            force: false,
            allow_untracked: false,
        };
        let may_go = || {
            let looked = async {
                self.still_unneeded(&real, &request.path, request).await?;
                // git does not look at these.
                if request.keep_ignored_files
                    && let Some(file) = git.ignored_file(&real).await.map_err(git_failed)?
                {
                    return Err(Stop::Kept(format!("has ignored files ({file})")));
                }
                self.nobody_in(&real).await
            };
            looked.boxed()
        };
        self.remove_unasked(&removal, Some(count), &request.entry, &may_go)
            .await?;
        Ok(WorktreeRemoval::Removed {
            bytes: Some(bytes),
            shipped,
        })
    }
}

#[async_trait]
impl FolderInUse for Shared {
    async fn reason_to_keep(&self, folder: &Path) -> Option<String> {
        let real = tokio::fs::canonicalize(folder).await;
        let (Ok(real), Some(named)) = (real, folder.to_str()) else {
            return Some("its path cannot be read".to_owned());
        };
        if let Err(stop) = self.get().users_of(&real, named, &[]).await {
            return Some(stop.into_reason());
        }
        if let Some(reason) = occupied(&self.get().processes, &real).await {
            return Some(reason);
        }
        // Itself as a submodule: its own `.git` is what is asked about.
        let measured = measure_beside(&real, &[], std::slice::from_ref(&real)).await;
        measured.keep.map(|keep| match keep {
            Keep::Repository => "has a repository of its own inside".to_owned(),
            Keep::NotInspected => "could not be looked through".to_owned(),
        })
    }
}

#[async_trait]
impl WorktreeCleanup for Shared {
    async fn place(&self, worktree: &str) -> WorktreePlace {
        self.get().place_of(worktree).await
    }

    async fn remove(&self, mut worktree: UnneededWorktree) -> WorktreeRemoval {
        // Compared with what threads and projects name.
        let path = resolve_path(Path::new(&worktree.path), "");
        worktree.path = path.to_string_lossy().into_owned();
        let services = self.clone();
        // Dropped halfway, it would leave pieces.
        let removal = tokio::spawn(async move {
            let services = services.get();
            let outcome = services.remove_unneeded(&worktree).await;
            if matches!(&outcome, Err(Stop::Kept(reason)) if reason == CHANGED) {
                // Nothing watches an idle worktree: record the branch it is
                // on, so that the next sweep can apply the rules to it.
                services.follow_checked_out(&worktree.path).await;
            }
            let is_gone = match &outcome {
                Ok(WorktreeRemoval::Removed { .. }) => true,
                Ok(WorktreeRemoval::Checkouts { removed, .. }) => {
                    !worktree.dry_run && removed.iter().any(|it| it.path == worktree.path)
                }
                _ => false,
            };
            if is_gone {
                let broadcaster = services.broadcaster.clone();
                tokio::spawn(async move {
                    if let Err(error) = broadcaster.refresh_local_status(&worktree.path).await {
                        tracing::warn!(%error, "could not read the status of a removed worktree");
                    }
                });
            }
            outcome
        });
        match removal.await {
            Ok(Ok(outcome)) => outcome,
            Ok(Err(Stop::Kept(reason))) => WorktreeRemoval::Kept(reason),
            Ok(Err(Stop::NotShipped(reason))) => WorktreeRemoval::NotShipped(reason),
            Ok(Err(Stop::Failed(reason))) => WorktreeRemoval::Failed(reason),
            Err(error) => WorktreeRemoval::Failed(error.to_string()),
        }
    }

    async fn finish(&self, dry_run: bool) -> Result<Vec<FinishedRemoval>, Cause> {
        let services = self.clone();
        // Dropped halfway, it would leave pieces of its own.
        let finished = tokio::spawn(async move { services.get().finish_removals(dry_run).await });
        finished.await.map_err(cause)?
    }

    async fn unused(&self) -> Result<Vec<UnusedFolder>, Cause> {
        self.get().unused_folders().await
    }
}
