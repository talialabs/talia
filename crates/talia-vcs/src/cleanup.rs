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
//! imported from, that has submodules, or in which any program runs.

mod scratch;

use std::path::{Path, PathBuf};

use async_trait::async_trait;
use talia_git::{
    RemoteStatusOptions, RemoveWorktree, UnsavedWork, WorktreeState, is_home_in_worktree,
    is_own_worktree_name, resolve_path, worktrees_directory,
};
use talia_kernel::{
    Cause, ShippedRule, UnneededWorktree, UnusedFolder, WorktreeCleanup, WorktreePlace,
    WorktreeRemoval,
};

use crate::at_risk::{Loss, occupied, what_would_be_lost};
use crate::broadcaster::real_folder;
use crate::feature::{Services, Shared};
use crate::measure::Keep;
use crate::places::threads_in;
use crate::records;

const OUTSIDE: &str = "outside the managed worktree folder";
const CHANGED: &str = "repository or branch changed";

/// Why a removal ends before anything is removed.
enum Stop {
    Kept(String),
    Failed(String),
    NotShipped(Option<String>),
}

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
        Loss::Work(UnsavedWork::Unchecked(file)) => {
            return Stop::Kept(format!("has files that git status does not check ({file})"));
        }
        Loss::Work(UnsavedWork::Submodule) => "has submodules",
        Loss::Work(UnsavedWork::InSubmodule(_)) => "submodule has local files",
    };
    kept(reason)
}

impl Services {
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
        match tokio::fs::symlink_metadata(&path).await {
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
        let Ok(real) = tokio::fs::canonicalize(&path).await else {
            return off_limits("worktree could not be fully inspected");
        };
        let scratch = self.scratch_root().await;
        let is_scratch = scratch.is_some() && real.parent() == scratch.as_deref();
        let roots = self.own_worktree_roots().await;
        let is_below = |root: &PathBuf| real != *root && real.starts_with(root);
        if !is_scratch && !roots.iter().any(is_below) {
            let roots = self.named_worktree_roots().await;
            let is_made_there = |root: &PathBuf| {
                let below = real.strip_prefix(root);
                let name = real.file_name().and_then(|name| name.to_str());
                below.is_ok_and(|below| below.components().count() == 2)
                    && name.is_some_and(is_own_worktree_name)
            };
            if !roots.iter().any(is_made_there) {
                return off_limits(OUTSIDE);
            }
            let names = [path.as_path(), real.as_path()];
            if self.neighbours.worktree_of_theirs(&names).await.is_some() {
                return off_limits("in a folder that T3 Code may use too");
            }
        }
        let shared = self
            .imported
            .as_ref()
            .is_some_and(|imported| imported.has_folder(&path) || imported.has_folder(&real));
        if shared {
            return off_limits("also used by the server that this data was imported from");
        }
        if is_scratch {
            WorktreePlace::Scratch(real)
        } else {
            WorktreePlace::Ours(real)
        }
    }

    /// Projects, threads and tasks that have the folder or one inside it.
    async fn users_of(&self, real: &Path, request: &UnneededWorktree) -> Result<(), Stop> {
        let projects = records::projects(&self.store).await.map_err(failed)?;
        for project in projects.values() {
            for folder in std::iter::once(&project.workspace_root).chain(&project.tracked_folders) {
                let named = Path::new(folder);
                if named.starts_with(&request.path)
                    || named.starts_with(real)
                    || Path::new(&real_folder(folder).await).starts_with(real)
                {
                    return Err(kept("contains a project checkout"));
                }
            }
        }
        let threads = threads_in(&self.store, &request.path)
            .await
            .map_err(failed)?;
        let is_expected = |id: &String| request.threads.iter().any(|it| it.as_str() == id);
        if !threads.iter().all(is_expected) {
            return Err(kept("a thread uses it"));
        }
        for path in [Path::new(&request.path), real] {
            let path = path.to_string_lossy();
            let is_task = records::is_task_folder(&self.store, &path).await;
            if is_task.map_err(failed)? {
                return Err(kept("belongs to a task in several repositories"));
            }
        }
        Ok(())
    }

    /// The commit checked out in the worktree, if git sees nothing that keeps
    /// it.
    async fn clean_head(&self, real: &Path, request: &UnneededWorktree) -> Result<String, Stop> {
        let git = &self.workflow.git;
        let state = git.inspect_worktree(real, &request.branch).await;
        let head = match state.map_err(git_failed)? {
            WorktreeState::Keep(reason) => return Err(Stop::Kept(reason)),
            WorktreeState::Clean { head } => head,
        };
        // Asked for before the pull request and the walk through all files:
        // most worktrees stay for this.
        if let Some(work) = git.unsaved_work(real).await.map_err(git_failed)? {
            return Err(at_risk(Loss::Work(work)));
        }
        if request.keep_ignored_files
            && let Some(file) = git.ignored_file(real).await.map_err(git_failed)?
        {
            return Err(Stop::Kept(format!("has ignored files ({file})")));
        }
        Ok(head)
    }

    /// Which of the rules says that the commits are elsewhere.
    async fn shipped_by(
        &self,
        real: &Path,
        request: &UnneededWorktree,
        head: &str,
        rule: ShippedRule,
    ) -> Result<String, Stop> {
        let git = &self.workflow.git;
        let base = git.shipped_ref(Path::new(&request.project_root)).await;
        let base = base.map_err(git_failed)?;
        let Some(base) = base else {
            let reason = "default branch is unavailable".to_owned();
            return Err(Stop::NotShipped(Some(reason)));
        };
        // Only what was fetched counts: with less of it known, more is kept.
        let integrated = git.is_contained(real, head, &base.name).await;
        let integrated = integrated.map_err(git_failed)?;
        if rule.unchanged && integrated {
            let of = if base.is_remote { "default" } else { "project" };
            return Ok(format!("no commits beyond the {of} branch"));
        }
        if rule.merged && !base.is_remote {
            let reason = "no remote is configured for merged-worktree cleanup".to_owned();
            return Err(Stop::NotShipped((!rule.unchanged).then_some(reason)));
        }
        if rule.merged {
            let options = RemoteStatusOptions {
                refresh_upstream: false,
                ..RemoteStatusOptions::default()
            };
            let details = git.status_details_remote(real, options).await;
            let details = details.map_err(git_failed)?;
            let same = details.branch.as_deref() == Some(request.branch.as_str());
            let cwd = real.to_string_lossy();
            if same && !details.is_default_branch {
                let found = self.workflow.merged_pull_request(&cwd, &details).await;
                if found
                    .map_err(failed)?
                    .is_some_and(|exact| exact || integrated)
                {
                    return Ok("pull request was merged".to_owned());
                }
            }
        }
        Err(Stop::NotShipped(None))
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
            WorktreePlace::Ours(real) => real,
        };
        self.users_of(&real, request).await?;
        let head = self.clean_head(&real, request).await?;
        let shipped = match request.only_if {
            Some(rule) => Some(self.shipped_by(&real, request, &head, rule).await?),
            None => None,
        };
        if let Some(reason) = occupied(&real).await {
            return Err(Stop::Kept(reason));
        }
        let git = &self.workflow.git;
        what_would_be_lost(git, &real).await.map_err(at_risk)?;

        // That took its time. From here on no turn starts in it, and everything
        // is looked at again. A turn holds the first of these when it asks for
        // the second.
        let _lease = self.leases.undo(&request.path).await;
        let _one = self.restores.hold(Path::new(&request.path)).await;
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
        let bytes = what_would_be_lost(git, &real).await.map_err(at_risk)?;
        self.users_of(&real, request).await?;
        if let Some(reason) = occupied(&real).await {
            return Err(Stop::Kept(reason));
        }
        if request.dry_run {
            return Ok(WorktreeRemoval::WouldRemove { shipped });
        }
        // Without force git's own checks come once more.
        let removal = RemoveWorktree {
            cwd: request.project_root.clone().into(),
            path: real,
            force: false,
            allow_untracked: false,
        };
        let removed = git.remove_worktree(&removal).await;
        removed.map_err(git_failed)?;
        Ok(WorktreeRemoval::Removed {
            bytes: Some(bytes),
            shipped,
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
            if matches!(outcome, Ok(WorktreeRemoval::Removed { .. })) {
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

    async fn unused(&self) -> Result<Vec<UnusedFolder>, Cause> {
        self.get().unused_folders().await
    }
}
