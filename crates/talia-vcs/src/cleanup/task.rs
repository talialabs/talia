//! The folder of a task in several repositories, of a thread that needs it no
//! more (`removeTaskFolder`, `inspectCheckout` and `unshippedReason` of
//! `storageCleanup.ts`). Each checkout passes what a single worktree does, or
//! stays, and with it the checkouts that hold it. `tasks/remove.rs` deletes.

use std::path::{Path, PathBuf};

use futures_util::FutureExt as _;
use talia_git::{Invoke, UnsavedWork, WorktreeState};
use talia_kernel::{
    FolderLease, RemovedCheckout, UnneededWorktree, WorktreePlace, WorktreeRemoval,
};

use super::{MayGo, OUTSIDE, Stop, at_risk, failed, git_failed, kept};
use crate::at_risk::{Loss, what_would_be_lost_beside};
use crate::feature::Services;
use crate::records;
use crate::restore::real_location;
use crate::tasks::{
    Commands, ELSEWHERE, Folder, ONLY_HERE, Removal, Teardown, Who, checkouts, holds_only, is_gone,
    is_only_links, lies_in, store, unregister_gone,
};

const HOLDS_KEPT: &str = "holds a repository that was kept";

/// What a removal of a task folder asks for each checkout.
#[derive(Clone, Copy)]
pub(crate) struct Unneeded<'a> {
    /// The real path of the whole folder.
    pub root: &'a Path,
    pub request: &'a UnneededWorktree,
    /// The project checkout's commit that a rule about commits passed.
    pub shipped_head: Option<&'a str>,
}

impl Services {
    /// Why the checkout stays, or how many bytes it frees. `nested` are the
    /// places below it of other checkouts of the folder.
    pub(crate) async fn look_at_checkout(
        &self,
        folder: &Folder,
        (repository, worktree): (&str, &str),
        nested: &[PathBuf],
        unneeded: Unneeded<'_>,
    ) -> Result<u64, String> {
        let looked = self.checkout_state(folder, (repository, worktree), nested, unneeded);
        looked.await.map_err(Stop::into_reason)
    }

    async fn checkout_state(
        &self,
        folder: &Folder,
        (repository, worktree): (&str, &str),
        nested: &[PathBuf],
        Unneeded {
            request,
            shipped_head,
            ..
        }: Unneeded<'_>,
    ) -> Result<u64, Stop> {
        let git = &self.workflow.git;
        let real = real_location(Path::new(worktree)).await;
        let is_project = worktree == folder.project_path;
        // The next turn of a live thread makes all of them on its own branch. A
        // deleted one's agent may have switched the others: their branches stay.
        let is_live = !request.threads.is_empty();
        let branch = (is_project || is_live).then_some(request.branch.as_str());
        let state = git.inspect_worktree(&real, branch).await;
        let head = match state.map_err(git_failed)? {
            WorktreeState::Keep(reason) => return Err(Stop::Kept(reason)),
            WorktreeState::Clean { head } => head,
        };
        // Cheaper than the walk through all files, which asks again.
        self.no_files(&real, nested, request).await?;
        match shipped_head {
            Some(shipped) if is_project && head != shipped => {
                return Err(kept("commit changed since check"));
            }
            Some(_) if !is_project => self.pushed_or_merged(repository, &real, &head).await?,
            _ => {}
        }
        let lost = what_would_be_lost_beside(git, &real, nested).await;
        lost.map_err(at_risk)
    }

    /// Nothing that is not committed, apart from the `nested` checkouts.
    async fn no_files(
        &self,
        real: &Path,
        nested: &[PathBuf],
        request: &UnneededWorktree,
    ) -> Result<(), Stop> {
        let git = &self.workflow.git;
        let names: Vec<String> = nested
            .iter()
            .map(|it| it.to_string_lossy().into_owned())
            .collect();
        let work = git.unsaved_work_beside(real, &names).await;
        match work.map_err(git_failed)? {
            Some(UnsavedWork::Submodule) => return Err(kept("has submodules")),
            Some(work) => return Err(at_risk(Loss::Work(work))),
            None => {}
        }
        if request.keep_ignored_files {
            let inside: Vec<PathBuf> = nested.iter().map(|it| real.join(it)).collect();
            for file in git.ignored_files(real).await.map_err(git_failed)? {
                // The folder with the task's other checkouts is none of the user's files.
                if !holds_only(real.join(&file), inside.clone()).await {
                    return Err(Stop::Kept(format!("has ignored files ({file})")));
                }
            }
        }
        Ok(())
    }

    /// Asked right before one of the folder's checkouts goes. Whoever came to
    /// any part of the folder since keeps what is left of it. A forced git does
    /// not look at the files, and none looks at the ignored ones.
    pub(crate) async fn may_checkout_go(
        &self,
        folder: &Folder,
        real: &Path,
        nested: &[PathBuf],
        Unneeded { root, request, .. }: Unneeded<'_>,
    ) -> Result<(), Stop> {
        self.still_unneeded(root, &folder.root, request).await?;
        self.no_files(real, nested, request).await?;
        self.nobody_in(root).await
    }

    /// Asked right before the project's command takes the whole folder: the wait
    /// for its turn can last minutes.
    async fn may_all_go(&self, folder: &Folder, unneeded: Unneeded<'_>) -> Result<(), Stop> {
        let Unneeded { root, request, .. } = unneeded;
        self.still_unneeded(root, &folder.root, request).await?;
        let found = self.look_at_task(folder, unneeded).await;
        if let Some((path, reason)) = found.kept.first() {
            return Err(Stop::Kept(format!("{path} {reason}")));
        }
        self.nobody_in(root).await
    }

    /// The rules about commits look at the project's checkout only.
    async fn pushed_or_merged(
        &self,
        repository: &str,
        worktree: &Path,
        head: &str,
    ) -> Result<(), Stop> {
        let git = &self.workflow.git;
        let args = [
            "for-each-ref",
            "--count=1",
            "--format=%(refname)",
            "--contains",
            head,
            "refs/remotes",
        ];
        let pushed = Invoke::new("StorageCleanup.checkoutPushed", worktree, args);
        let pushed = git.run(pushed).await.map_err(git_failed)?;
        if !pushed.stdout.trim_ascii().is_empty() {
            return Ok(());
        }
        let merged = git.is_contained(Path::new(repository), head, "HEAD").await;
        match merged.map_err(git_failed)? {
            true => Ok(()),
            false => Err(kept("has commits that are not merged or pushed")),
        }
    }

    /// What would go now of the folder, and what stays: nothing is touched.
    async fn look_at_task(&self, folder: &Folder, unneeded: Unneeded<'_>) -> Removal {
        let mut found = Removal::default();
        let all = checkouts(folder);
        for (repository, worktree) in &all {
            if tokio::fs::symlink_metadata(worktree).await.is_err() {
                continue;
            }
            let below = |path: &str| Path::new(path).starts_with(worktree) && path != worktree;
            if found.kept.iter().any(|(path, _)| below(path)) {
                found.kept.push((worktree.clone(), HOLDS_KEPT.to_owned()));
                continue;
            }
            if !lies_in(folder, worktree) {
                found.kept.push((worktree.clone(), ELSEWHERE.to_owned()));
                continue;
            }
            let nested: Vec<PathBuf> = all
                .iter()
                .filter(|(_, other)| below(other))
                .filter_map(|(_, other)| Path::new(other).strip_prefix(worktree).ok())
                .map(Path::to_path_buf)
                .collect();
            let looked = self.look_at_checkout(folder, (repository, worktree), &nested, unneeded);
            match looked.await {
                Ok(bytes) => found.removed.push((worktree.clone(), Some(bytes))),
                Err(reason) => found.kept.push((worktree.clone(), reason)),
            }
        }
        let all: Vec<String> = all.into_iter().map(|(_, worktree)| worktree).collect();
        let project = &folder.project_path;
        let holds_kept = |(path, _): &(String, String)| Path::new(path).starts_with(project);
        if !folder.project_is_worktree && !found.kept.iter().any(holds_kept) {
            match is_only_links(project, &all).await {
                true if is_gone(project) => {}
                true => found.removed.push((project.clone(), None)),
                false => found.kept.push((project.clone(), ONLY_HERE.to_owned())),
            }
        }
        if found.kept.is_empty() && !is_only_links(&folder.root, &all).await {
            found.kept.push((folder.root.clone(), ONLY_HERE.to_owned()));
        }
        found
    }

    /// A turn, a terminal and a git action each hold the checkouts they use, not
    /// the folder around them. In the order of a turn (`leases.rs`).
    pub(super) async fn hold_task(&self, folder: &Folder) -> Vec<FolderLease> {
        let root = real_location(Path::new(&folder.root)).await;
        let mut inside = vec![real_location(Path::new(&folder.project_path)).await];
        for (_, worktree) in checkouts(folder) {
            inside.push(real_location(Path::new(&worktree)).await);
        }
        // One that a link leads out of the folder stays anyway. Two names of one
        // would wait for each other.
        inside.retain(|it| *it != root && it.starts_with(&root));
        inside.sort();
        inside.dedup();
        let mut held = vec![self.leases.undo(&folder.root, true).await];
        for checkout in inside {
            held.push(self.leases.folder(&checkout).await);
        }
        held
    }

    async fn task_at(&self, path: &str) -> Result<Folder, Stop> {
        let found = store::find_containing(&self.store, path).await;
        let found = found.map_err(|error| failed(error.detail))?;
        found.ok_or_else(|| kept("worktree moved since check"))
    }

    pub(super) async fn remove_task(
        &self,
        root: &Path,
        request: &UnneededWorktree,
    ) -> Result<WorktreeRemoval, Stop> {
        let folder = self.task_at(&request.path).await?;
        // The thread's own place is the project's folder in it.
        if request.path != folder.project_path
            && real_location(Path::new(&request.path)).await
                != real_location(Path::new(&folder.project_path)).await
        {
            return Err(kept("belongs to a task in several repositories"));
        }
        // Without a record of its own nothing could be made again.
        if !self.is_managed_worktree(&folder.root).await {
            return Err(kept(OUTSIDE));
        }
        let is_deleted = request.threads.is_empty();
        // A restore runs that command again, but not for everyone, and only while
        // it is approved as it is written. Then plain checkouts would come back.
        if !is_deleted && self.is_laid_out(&folder) {
            return Err(kept("project lays out its worktree folders by a command"));
        }
        self.users_of(root, &folder.root, &request.threads).await?;
        for (_, worktree) in checkouts(&folder) {
            let real = real_location(Path::new(&worktree)).await;
            self.own_refresh_over(&real, &worktree).await;
        }
        let mut shipped = None;
        let mut shipped_head = None;
        if let Some(rule) = request.only_if {
            // Without the project's checkout those rules have nothing to read.
            if !folder.project_is_worktree {
                return Err(Stop::NotShipped(None));
            }
            let real = real_location(Path::new(&folder.project_path)).await;
            let state = self
                .workflow
                .git
                .inspect_worktree(&real, Some(&request.branch));
            let head = match state.await.map_err(git_failed)? {
                WorktreeState::Keep(reason) => return Err(Stop::Kept(reason)),
                WorktreeState::Clean { head } => head,
            };
            shipped = Some(self.shipped_by(&real, request, &head, rule).await?);
            shipped_head = Some(head);
        }
        let unneeded = Unneeded {
            root,
            request,
            shipped_head: shipped_head.as_deref(),
        };
        self.nobody_in(root).await?;
        let mut found = self.look_at_task(&folder, unneeded).await;
        if request.dry_run || (found.removed.is_empty() && !found.kept.is_empty()) {
            return Ok(outcome(found, shipped));
        }

        // From here on no turn starts anywhere in it, and everything is looked
        // at again.
        let _leases = self.hold_task(&folder).await;
        self.still_unneeded(root, &folder.root, request).await?;
        if self.task_at(&request.path).await? != folder {
            return Err(kept("task folder changed since check"));
        }
        if !matches!(self.place_of(&request.path).await, WorktreePlace::Task { root: now, .. } if now == root)
        {
            return Err(kept("worktree moved since check"));
        }
        let mut has_run = false;
        if is_deleted && self.has_remove_command(&folder) {
            found = self.look_at_task(&folder, unneeded).await;
            // It cannot be told which checkouts to keep.
            if found.kept.is_empty() {
                let commands = self.commands_of_deleted(&folder).await?;
                let may_run = || self.may_all_go(&folder, unneeded).boxed();
                let (cwd, may_run) = (&folder.project_root, Some(&may_run as MayGo<'_>));
                let ran = self.run_remove_command(cwd, &folder, commands, may_run);
                has_run = ran.await.map_err(failed)? == Teardown::Ran;
            }
            self.still_unneeded(root, &folder.root, request).await?;
        }
        self.nobody_in(root).await?;
        // A live thread gets all of it back with its next turn, by the record.
        let removal = self.remove_checkouts(&folder, is_deleted, Who::Unneeded(unneeded));
        let mut removal = removal.await.map_err(|error| failed(error.detail))?;
        if has_run {
            for (repository, worktree) in checkouts(&folder) {
                unregister_gone(&self.workflow.git, &repository, &worktree).await;
            }
        }
        // What the project's command took went by the look before it.
        for (path, bytes) in found.removed {
            let is_named = removal.removed.iter().any(|(it, _)| *it == path)
                || removal.kept.iter().any(|(it, _)| *it == path);
            if !is_named && tokio::fs::symlink_metadata(&path).await.is_err() {
                removal.removed.push((path, bytes));
            }
        }
        Ok(outcome(removal, shipped))
    }

    /// A thread that came through a link below full access runs no command of
    /// the project's (`projectCommandsForLink`). Stricter: no such link at all.
    async fn commands_of_deleted(&self, folder: &Folder) -> Result<Commands, Stop> {
        let linked = records::is_linked_in(&self.store, &folder.root).await;
        Ok(match linked.map_err(failed)? {
            true => Commands::RequestNotPermitted,
            false => Commands::Permitted,
        })
    }
}

fn outcome(found: Removal, shipped: Option<String>) -> WorktreeRemoval {
    let removed = found.removed.into_iter();
    WorktreeRemoval::Checkouts {
        removed: removed
            .map(|(path, bytes)| RemovedCheckout { path, bytes })
            .collect(),
        kept: found.kept,
        shipped,
    }
}
