//! Everything of task folders that deletes.
//!
//! Nothing here deletes a folder with what is in it. A checkout goes through
//! `git worktree remove`, and only one that is itself in the task folder
//! ([`lies_in`]); beside the checkouts only links and the folders that leaves
//! empty are removed. git is forced only for a checkout that the same call, or
//! the launch that is taken back, made ([`Services::discard_created`],
//! [`Services::discard_checkout`]), and for one that differs from its commit
//! only in the gitlinks of nested checkouts that this removal took out
//! ([`nested_gitlinks_only`]). The storage cleanup decides in
//! `cleanup/task.rs` which checkouts may go.

use std::path::{Path, PathBuf};

use futures_util::FutureExt as _;
use talia_git::{GitDriver, Invoke, RemoveWorktree};

use super::create::{MadeBranch, still_at};
use super::layout::{Asker, Cleared, Commands, LayoutRun};
use super::{Folder, Operation, TaskError, by_depth, store};
use crate::at_risk::{reason_to_keep_beside, what_would_be_lost_beside};
use crate::cleanup::leftovers::entry_at;
use crate::cleanup::{MayGo, Stop, Unneeded};
use crate::error::VcsError;
use crate::feature::Services;
use crate::places::threads_in;
use crate::restore::real_location;
use talia_contracts_rpc::WorktreeLayoutCommandKind as Kind;

/// What became of the project's remove command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Teardown {
    Ran,
    /// There is none, or something else kept it from running.
    NotRun,
    /// It was left out, because it would take what is not to go.
    Unsaved,
}

/// Why, when a checkout is locked or holds work.
const UNSAVED: &str = "a checkout is locked, or the folder holds work that is nowhere else.";

fn left_out(folder: &Folder, reason: &str) {
    tracing::info!(
        root = folder.root,
        reason,
        "the layout remove command was left out"
    );
}

/// Unlinks links and removes the folders that leaves empty; files and
/// checkouts stay. True when nothing of `target` is left.
pub(crate) fn remove_links(target: &Path) -> bool {
    let Ok(found) = std::fs::symlink_metadata(target) else {
        return !target.exists();
    };
    if found.is_symlink() {
        return std::fs::remove_file(target).is_ok();
    }
    if !found.is_dir() || target.join(".git").exists() {
        return false;
    }
    let Ok(entries) = std::fs::read_dir(target) else {
        return false;
    };
    let mut empty = true;
    for entry in entries {
        let Ok(entry) = entry else {
            return false;
        };
        let is_file = entry.file_type().map_or(true, |kind| kind.is_file());
        if is_file || !remove_links(&entry.path()) {
            empty = false;
        }
    }
    // Refuses a folder that is not empty.
    empty && std::fs::remove_dir(target).is_ok()
}

/// Whether [`remove_links`] would leave nothing.
fn holds_only_links(target: &Path) -> bool {
    let Ok(found) = std::fs::symlink_metadata(target) else {
        return !target.exists();
    };
    if found.is_symlink() {
        return true;
    }
    if !found.is_dir() || target.join(".git").exists() {
        return false;
    }
    std::fs::read_dir(target).is_ok_and(|mut entries| {
        entries.all(|entry| {
            entry.is_ok_and(|entry| {
                let is_file = entry.file_type().map_or(true, |kind| kind.is_file());
                !is_file && holds_only_links(&entry.path())
            })
        })
    })
}

/// A folder that stays keeps its links.
async fn links_gone(target: &str) -> bool {
    let target = PathBuf::from(target);
    let removed =
        tokio::task::spawn_blocking(move || holds_only_links(&target) && remove_links(&target));
    removed.await.unwrap_or(false)
}

/// Takes away the link at `target` if it leads to `source`, which is what this
/// server made it for. False when something else is there.
pub(super) fn unlink_for_worktree(source: &Path, target: &Path) -> std::io::Result<bool> {
    let leads_to = std::fs::read_link(target)?;
    let base = target.parent().unwrap_or(Path::new("/"));
    if talia_git::resolve_path(base, &leads_to.to_string_lossy()) != source {
        return Ok(false);
    }
    std::fs::remove_file(target)?;
    Ok(true)
}

/// Removes an empty folder, never one with anything in it.
pub(super) fn remove_empty(folder: &Path) {
    let _ = std::fs::remove_dir(folder);
}

/// git follows a link, to a checkout of the user's own. So only what is itself
/// in the task folder is removed: no link, and in it where it really is. The
/// project's checkout may be the folder itself.
pub(crate) fn lies_in(folder: &Folder, worktree: &str) -> bool {
    let is_link = std::fs::symlink_metadata(worktree).map_or(true, |it| it.is_symlink());
    if is_link {
        return false;
    }
    let real = (
        std::fs::canonicalize(&folder.root),
        std::fs::canonicalize(worktree),
    );
    let (Ok(root), Ok(real)) = real else {
        return false;
    };
    real.starts_with(&root) && (real != root || worktree == folder.project_path)
}

pub(crate) const ELSEWHERE: &str = "is a link or lies outside the task folder";

/// The one way a checkout of a task folder is removed. An error is why it
/// stays.
async fn git_remove(
    git: &GitDriver,
    folder: &Folder,
    repository: &str,
    worktree: &str,
    force: bool,
) -> Result<(), String> {
    if !lies_in(folder, worktree) {
        return Err(ELSEWHERE.to_owned());
    }
    let request = RemoveWorktree {
        cwd: repository.into(),
        path: worktree.into(),
        force,
        allow_untracked: false,
    };
    let removed = git.remove_worktree(&request).await;
    removed.map_err(|error| error.to_string())
}

/// Whether all that is in `folder` outside `checkouts` is links and the folders
/// they are in. The paths are real ones.
fn only_links_beside(folder: &Path, checkouts: &[PathBuf]) -> bool {
    if checkouts.iter().any(|it| it == folder) {
        return true;
    }
    std::fs::read_dir(folder).is_ok_and(|mut entries| {
        entries.all(|entry| {
            entry.is_ok_and(|entry| match entry.file_type() {
                Ok(kind) if kind.is_symlink() => true,
                Ok(kind) if kind.is_dir() => {
                    let path = entry.path();
                    checkouts.contains(&path)
                        || (!path.join(".git").exists() && only_links_beside(&path, checkouts))
                }
                _ => false,
            })
        })
    })
}

/// [`only_links_beside`] off the async threads; also true for one of the
/// `checkouts` itself.
pub(crate) async fn holds_only(folder: PathBuf, checkouts: Vec<PathBuf>) -> bool {
    let holds = tokio::task::spawn_blocking(move || {
        checkouts.iter().any(|it| it.starts_with(&folder)) && only_links_beside(&folder, &checkouts)
    });
    holds.await.unwrap_or(false)
}

/// Whose removal it is, which decides what keeps a checkout.
#[derive(Clone, Copy)]
pub(crate) enum Who<'a> {
    /// Somebody asked for it.
    Asked,
    /// The storage cleanup.
    Unneeded(Unneeded<'a>),
}

pub(crate) const ONLY_HERE: &str = "has files that exist only in this folder";

/// Whether `folder`, where it is there, has nothing beside the `checkouts` but
/// links and the folders they are in.
pub(crate) async fn is_only_links(folder: &str, checkouts: &[String]) -> bool {
    let folder = real_location(Path::new(folder)).await;
    let mut real = Vec::new();
    for checkout in checkouts {
        real.push(real_location(Path::new(checkout)).await);
    }
    let looked = move || is_gone(&folder) || only_links_beside(&folder, &real);
    tokio::task::spawn_blocking(looked).await.unwrap_or(false)
}

/// Paths of checkouts, with the bytes that went or why they stay.
#[derive(Debug, Default)]
pub(crate) struct Removal {
    pub removed: Vec<(String, Option<u64>)>,
    pub kept: Vec<(String, String)>,
}

/// Nothing is at the path. What cannot be looked at counts as there.
pub(crate) fn is_gone(path: impl AsRef<Path>) -> bool {
    let looked = std::fs::symlink_metadata(path);
    looked.is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
}

/// The places below `checkout` of recorded checkouts that are not there any
/// more. One with anything in its place counts as a change.
fn gone_inside(folder: &Folder, checkout: &str) -> Vec<PathBuf> {
    folder
        .repositories
        .iter()
        .map(|it| it.worktree_path.as_str())
        .filter(|inner| holds(checkout, inner) && is_gone(inner))
        .filter_map(|inner| Path::new(inner).strip_prefix(checkout).ok())
        .map(Path::to_path_buf)
        .collect()
}

/// Whether the only gitlinks whose folder is gone are those of `nested`
/// checkouts. git removes such a checkout only with force, and `git status`
/// cannot see files in any other gitlink's folder (`nestedGitlinksOnly`).
async fn nested_gitlinks_only(git: &GitDriver, worktree: &Path, nested: &[PathBuf]) -> bool {
    if nested.is_empty() {
        return false;
    }
    let args = ["ls-files", "--stage", "-z"];
    let mut list = Invoke::new("StorageCleanup.nestedGitlinks", worktree, args);
    list.max_output_bytes = 16 * 1024 * 1024;
    let Ok(listed) = git.run(list).await else {
        return false;
    };
    if listed.stdout_truncated {
        return false;
    }
    let mut found = false;
    let links = listed.stdout.split('\0');
    for entry in links.filter(|entry| entry.starts_with("160000 ")) {
        let Some((_, file)) = entry.split_once('\t') else {
            return false;
        };
        if nested.iter().any(|it| it == Path::new(file)) {
            found = true;
        } else if !is_gone(worktree.join(file)) {
            return false;
        }
    }
    found
}

/// Unregisters the one checkout at `worktree` if nothing is there.
/// `git worktree prune` would also drop those of the user's own that are only
/// out of reach for now, with what they have staged.
pub(crate) async fn unregister_gone(git: &GitDriver, repository: &str, worktree: &str) {
    if !is_gone(worktree) {
        return;
    }
    let args = ["worktree", "remove", "--", worktree];
    let mut remove = Invoke::new("TaskFolders.discard", Path::new(repository), args);
    // Most are not registered.
    remove.allow_non_zero_exit = true;
    if let Err(error) = git.run(remove).await {
        tracing::debug!(%error, repository, "could not unregister a checkout");
    }
}

async fn delete_branch(git: &GitDriver, repository: &str, branch: &str) {
    let deleted = git.delete_local_branch(Path::new(repository), branch, true);
    if let Err(error) = deleted.await {
        tracing::warn!(%error, repository, "could not delete the branch of an abandoned worktree");
    }
}

/// The checkouts of a task folder, children before the folders that hold them.
pub(crate) fn checkouts(folder: &Folder) -> Vec<(String, String)> {
    let mut all: Vec<(String, String)> = folder
        .repositories
        .iter()
        .map(|it| (it.repository_path.clone(), it.worktree_path.clone()))
        .collect();
    if folder.project_is_worktree {
        all.push((folder.project_root.clone(), folder.project_path.clone()));
    }
    all.sort_by_key(|(_, worktree)| by_depth(worktree));
    all
}

fn holds(holder: &str, other: &str) -> bool {
    holder != other && Path::new(other).starts_with(holder)
}

fn forget_within(record: &mut Folder, holder: &str) {
    record
        .repositories
        .retain(|it| !Path::new(&it.worktree_path).starts_with(holder));
}

impl Services {
    /// A checkout this call made and that did not work out, say after a
    /// failing hook. `branch` is one this call made too, with the commit git
    /// started it at: it is deleted while it still points there. False when the
    /// checkout stays.
    pub(super) async fn discard_checkout(
        &self,
        folder: &Folder,
        repository: &str,
        worktree: &str,
        branch: Option<(&str, &str)>,
    ) -> bool {
        let git = &self.workflow.git;
        if Path::new(worktree).join(".git").is_file()
            && let Err(error) = git_remove(git, folder, repository, worktree, true).await
        {
            tracing::warn!(%error, worktree, "could not remove a failed checkout");
            return false;
        }
        // Asked last, so that nothing slow lies between this and the deletion.
        if let Some((branch, at)) = branch
            && still_at(git, repository, branch, at).await
        {
            delete_branch(git, repository, branch).await;
        }
        true
    }

    /// Takes back a creation that failed or was cancelled, before any thread
    /// worked in it. `made_in` are the repositories where this attempt made
    /// `branch`, and `hooks` says whether git may run theirs. `laid_out` is
    /// whoever asked, when the project's command made the folder: its remove
    /// command goes first (`layoutStarted`).
    pub(crate) async fn discard_created(
        &self,
        folder: &Folder,
        branch: &str,
        made_in: &[MadeBranch],
        hooks: bool,
        laid_out: Option<&Asker>,
    ) {
        if let Some(asker) = laid_out
            && !self.run_discard_command(folder, branch, asker).await
        {
            return;
        }
        // Asked whether or not a command ran. A thread that is taken back with
        // the folder may be in it already.
        let own = laid_out.and_then(Asker::thread);
        if !self.no_other_thread_in(&folder.root, own).await {
            return;
        }
        let git = match hooks {
            true => self.workflow.git.clone(),
            false => self.workflow.git.without_hooks(),
        };
        let git = &git;
        let mut kept = false;
        for (repository, worktree) in checkouts(folder) {
            // What holds links only now, such as a linked project folder, is
            // handled below.
            if !Path::new(&worktree).join(".git").is_file() {
                continue;
            }
            if let Err(error) = git_remove(git, folder, &repository, &worktree, true).await {
                tracing::warn!(%error, worktree, "could not remove a checkout of a failed task folder");
                kept = true;
            }
        }
        // What the command deleted as files is still registered, and holds
        // its branch.
        if laid_out.is_some() {
            for (repository, worktree) in checkouts(folder) {
                unregister_gone(git, &repository, &worktree).await;
            }
            for MadeBranch { repository, .. } in made_in {
                let worktree = match *repository == folder.project_root {
                    true => folder.project_path.clone(),
                    false => folder.mapped(repository),
                };
                unregister_gone(git, repository, &worktree).await;
            }
        }
        for made in made_in {
            // What has moved on since holds commits, maybe in no other place.
            if let Some(at) = &made.started_at
                && !still_at(git, &made.repository, branch, at).await
            {
                continue;
            }
            delete_branch(git, &made.repository, branch).await;
        }
        kept = !links_gone(&folder.root).await || kept;
        if !kept && let Err(error) = store::forget(&self.store, &folder.root).await {
            tracing::warn!(%error, "could not forget a task folder");
        }
    }

    /// The remove command of a folder that is taken back, if it may run now.
    /// False when the folder is to stay as it is, and recorded: another thread
    /// came to use it, or the server stops.
    async fn run_discard_command(&self, folder: &Folder, branch: &str, asker: &Asker) -> bool {
        let Some(Cleared::Run(command)) = self.layout_command(folder, Kind::Remove, asker).await
        else {
            return true;
        };
        let Some(turn) = self.layout_turn(&folder.project_root, &self.stopping).await else {
            return false;
        };
        let own = asker.thread();
        let alone = || self.no_other_thread_in(&folder.root, own);
        if !alone().await {
            return false;
        }
        if let Err(reason) = self
            .still_cleared(folder, Kind::Remove, asker, &command)
            .await
        {
            tracing::info!(
                root = folder.root,
                reason,
                "the layout remove command was left out"
            );
            return true;
        }
        // The turn may have come with the stop.
        if self.stopping.is_cancelled() {
            return false;
        }
        let repositories: Vec<String> = folder
            .repositories
            .iter()
            .map(|it| it.repository_path.clone())
            .collect();
        let ran = self.run_layout(
            &turn,
            LayoutRun {
                operation: Operation::Remove,
                command: &command,
                folder,
                branch,
                base_branch: None,
                repositories: &repositories,
                checkouts: &[],
                new_folder: None,
                cancel: &self.stopping,
            },
        );
        if let Err(error) = ran.await {
            tracing::warn!(%error, "the layout remove command failed");
        }
        // The command can run for minutes: a thread may have come meanwhile.
        !self.stopping.is_cancelled() && alone().await
    }

    /// False when a thread besides `own` works in `root`, and in doubt.
    async fn no_other_thread_in(&self, root: &str, own: Option<&str>) -> bool {
        let users = threads_in(&self.store, root).await;
        let alone = users.is_ok_and(|users| users.iter().all(|it| Some(it.as_str()) == own));
        if !alone {
            tracing::warn!(root, "another thread uses the task folder");
        }
        alone
    }

    /// Why this checkout stays, or the bytes that went. git is forced only for
    /// the gitlinks of nested checkouts, and the check comes last.
    async fn remove_checked(
        &self,
        folder: &Folder,
        repository: &str,
        worktree: &str,
        who: Who<'_>,
    ) -> Result<Option<u64>, String> {
        if !lies_in(folder, worktree) {
            return Err(ELSEWHERE.to_owned());
        }
        let real = real_location(Path::new(worktree)).await;
        let git = &self.workflow.git;
        let nested = gone_inside(folder, worktree);
        let force = nested_gitlinks_only(git, &real, &nested).await;
        // A forced git does not look at the files again.
        let bytes = match who {
            Who::Asked => match reason_to_keep_beside(git, &real, true, &nested).await {
                Some(reason) => return Err(reason),
                None => None,
            },
            Who::Unneeded(unneeded) => {
                let checkout = (repository, worktree);
                let looked = self.look_at_checkout(folder, checkout, &nested, unneeded);
                Some(looked.await?)
            }
        };
        match who {
            Who::Asked => git_remove(git, folder, repository, worktree, force).await?,
            Who::Unneeded(unneeded) => {
                let request = RemoveWorktree {
                    cwd: repository.into(),
                    path: real.clone(),
                    force,
                    allow_untracked: false,
                };
                let may_go = || {
                    let looked = self.may_checkout_go(folder, &real, &nested, unneeded);
                    looked.boxed()
                };
                let entry = entry_at(&unneeded.request.entry, worktree);
                let removed = self.remove_unasked(&request, None, &entry, &may_go).await;
                removed.map_err(Stop::into_reason)?;
            }
        }
        Ok(bytes)
    }

    /// `vcs.removeWorktree` of a task folder: every checkout that holds
    /// nothing which is nowhere else, then what links to the project. What
    /// stays is reported, and stays recorded.
    pub(crate) async fn remove_task_folder(
        &self,
        cwd: &str,
        folder: Folder,
        commands: Commands,
    ) -> Result<(), VcsError> {
        let refused = |detail: String| {
            VcsError::command("TaskFolders.remove", "git worktree remove", cwd, &detail)
        };
        // Nobody works in it and no project lies in it, looked at for all of
        // it before anything goes.
        self.refuse_task_folder_in_use(cwd, &folder).await?;
        let real = real_location(Path::new(&folder.root)).await;
        if let Some(reason) = self.program_to_wait_for(&real).await {
            return Err(VcsError::Kept(reason));
        }

        // The project's own teardown goes first, only when every checkout may
        // go: it cannot be told which to keep.
        let teardown = self.run_remove_command(cwd, &folder, commands, None);
        let teardown = teardown.await?;
        if teardown == Teardown::Ran
            && let Some(reason) = self.program_to_wait_for(&real).await
        {
            return Err(VcsError::Kept(reason));
        }
        // A thread may have come to use it while this waited.
        self.refuse_task_folder_in_use(cwd, &folder).await?;

        let removal = self.remove_checkouts(&folder, true, Who::Asked).await;
        let Removal { kept, .. } = removal.map_err(|error| refused(error.detail))?;
        if kept.is_empty() {
            return Ok(());
        }
        let kept: Vec<String> = kept
            .iter()
            .map(|(path, reason)| format!("{path} ({reason})"))
            .collect();
        // It may clean up more than folders, and the thread is gone after this.
        let left_out = match teardown {
            Teardown::Unsaved => " The project's remove command was not run.",
            Teardown::Ran | Teardown::NotRun => "",
        };
        let kept = kept.join(", ");
        Err(VcsError::Kept(format!("Kept {kept}.{left_out}")))
    }

    /// Removes the checkouts that may go, then what links to the project. With
    /// `forget` the record shrinks to what stays; without it the folder can be
    /// made again. The caller holds the folder and knows that nobody uses it.
    pub(crate) async fn remove_checkouts(
        &self,
        folder: &Folder,
        forget: bool,
        who: Who<'_>,
    ) -> Result<Removal, TaskError> {
        let git = &self.workflow.git;
        let mut record = folder.clone();
        let mut removed: Vec<(String, Option<u64>)> = Vec::new();
        let mut kept: Vec<(String, String)> = Vec::new();
        // A checkout held by another stays recorded until that one goes: the
        // holder's check reads its missing gitlink as the folder's own.
        let holders: Vec<String> = checkouts(folder)
            .into_iter()
            .map(|(_, worktree)| worktree)
            .collect();
        let repositories = checkouts(folder).into_iter().filter(|(_, worktree)| {
            !folder.project_is_worktree || *worktree != folder.project_path
        });
        for (repository, worktree) in repositories {
            if kept.iter().any(|(path, _)| holds(&worktree, path)) {
                kept.push((worktree, "holds a repository that was kept".to_owned()));
                continue;
            }
            if is_gone(&worktree) {
                // Only this one: a prune would also drop the user's other
                // worktrees that are out of reach for now. A person who moved
                // it with `mv` can still repair it after a cleanup.
                if matches!(who, Who::Asked) {
                    unregister_gone(git, &repository, &worktree).await;
                }
            } else {
                let gone = self.remove_checked(folder, &repository, &worktree, who);
                match gone.await {
                    Ok(bytes) => removed.push((worktree.clone(), bytes)),
                    Err(reason) => {
                        kept.push((worktree, reason));
                        continue;
                    }
                }
            }
            if holders.iter().any(|holder| holds(holder, &worktree)) {
                continue;
            }
            forget_within(&mut record, &worktree);
            // After each one, so that a crash leaves a record like the disk.
            if forget {
                store::put(&self.store, &record, self.env.now().to_string()).await?;
            }
        }

        let project = folder.project_path.as_str();
        let holds_kept = kept.iter().any(|(path, _)| holds(project, path));
        if holds_kept {
            if Path::new(project).exists() {
                kept.push((
                    project.to_owned(),
                    "holds a repository that was kept".to_owned(),
                ));
            }
        } else if folder.project_is_worktree {
            let gone = match Path::new(project).exists() {
                true => {
                    let checked = self.remove_checked(folder, &folder.project_root, project, who);
                    checked.await.map(Some)
                }
                false => {
                    if matches!(who, Who::Asked) {
                        unregister_gone(git, &folder.project_root, project).await;
                    }
                    Ok(None)
                }
            };
            match gone {
                Err(reason) => kept.push((project.to_owned(), reason)),
                Ok(gone) => {
                    removed.extend(gone.map(|bytes| (project.to_owned(), bytes)));
                    if forget && !record.repositories.is_empty() {
                        forget_within(&mut record, project);
                        store::put(&self.store, &record, self.env.now().to_string()).await?;
                    }
                }
            }
        } else {
            let was_there = !is_gone(project);
            match links_gone(project).await {
                true => removed.extend(was_there.then(|| (project.to_owned(), None))),
                false => kept.push((project.to_owned(), ONLY_HERE.to_owned())),
            }
        }
        if kept.is_empty() && !links_gone(&folder.root).await {
            kept.push((folder.root.clone(), ONLY_HERE.to_owned()));
        }
        if forget && kept.is_empty() {
            store::forget(&self.store, &folder.root).await?;
        }
        Ok(Removal { removed, kept })
    }

    pub(crate) fn has_remove_command(&self, folder: &Folder) -> bool {
        super::layout::text(&folder.project_root, Kind::Remove).is_some()
    }

    /// Whether the project has a command that makes or removes such folders.
    pub(crate) fn is_laid_out(&self, folder: &Folder) -> bool {
        super::layout::text(&folder.project_root, Kind::Create).is_some()
            || self.has_remove_command(folder)
    }

    /// Runs the project's remove command, if it may run and nothing would be
    /// lost by it. `may_run` is asked last.
    pub(crate) async fn run_remove_command(
        &self,
        cwd: &str,
        folder: &Folder,
        commands: Commands,
        may_run: Option<MayGo<'_>>,
    ) -> Result<Teardown, VcsError> {
        let asker = Asker::Request(commands);
        let command = match self.layout_command(folder, Kind::Remove, &asker).await {
            Some(Cleared::Run(command)) => command,
            Some(Cleared::Refused(reason)) => {
                left_out(folder, reason);
                return Ok(Teardown::NotRun);
            }
            None => return Ok(Teardown::NotRun),
        };
        if !self.all_saved(folder).await {
            left_out(folder, UNSAVED);
            return Ok(Teardown::Unsaved);
        }
        let never = tokio_util::sync::CancellationToken::new();
        let Some(turn) = self.layout_turn(&folder.project_root, &never).await else {
            return Ok(Teardown::NotRun);
        };
        // The wait for a turn can be long: who uses the folder, the command,
        // its approval and the work are looked at again.
        self.refuse_task_folder_in_use(cwd, folder).await?;
        let cleared = self.still_cleared(folder, Kind::Remove, &asker, &command);
        if let Err(reason) = cleared.await {
            left_out(folder, reason);
            return Ok(Teardown::NotRun);
        }
        if !self.all_saved(folder).await {
            left_out(folder, UNSAVED);
            return Ok(Teardown::Unsaved);
        }
        if let Some(may_run) = may_run
            && let Err(stop) = may_run().await
        {
            left_out(folder, &stop.into_reason());
            return Ok(Teardown::NotRun);
        }
        let repositories: Vec<String> = folder
            .repositories
            .iter()
            .map(|it| it.repository_path.clone())
            .collect();
        let ran = self.run_layout(
            &turn,
            LayoutRun {
                operation: Operation::Remove,
                command: &command,
                folder,
                branch: "",
                base_branch: None,
                repositories: &repositories,
                checkouts: &[],
                new_folder: None,
                cancel: &never,
            },
        );
        if let Err(error) = ran.await {
            tracing::warn!(%error, "the layout remove command failed");
        }
        Ok(Teardown::Ran)
    }

    /// Whether nothing that is nowhere else would go with the whole folder:
    /// every checkout by itself, and beside them only links.
    pub(super) async fn all_saved(&self, folder: &Folder) -> bool {
        let git = &self.workflow.git;
        let all = checkouts(folder);
        let mut real = Vec::new();
        for (_, worktree) in &all {
            if !Path::new(worktree).exists() {
                continue;
            }
            if !lies_in(folder, worktree) || !Path::new(worktree).join(".git").is_file() {
                return false;
            }
            real.push((real_location(Path::new(worktree)).await, worktree));
        }
        for (checkout, recorded) in &real {
            // The project's command cannot be told to leave one alone.
            if crate::half::is_locked(checkout).await {
                return false;
            }
            let mut nested: Vec<PathBuf> = real
                .iter()
                .filter(|(other, _)| other != checkout)
                .filter_map(|(other, _)| other.strip_prefix(checkout).ok())
                .map(Path::to_path_buf)
                .collect();
            nested.extend(gone_inside(folder, recorded));
            let lost = what_would_be_lost_beside(git, checkout, &nested);
            if lost.await.is_err() {
                return false;
            }
        }
        let root = real_location(Path::new(&folder.root)).await;
        let real: Vec<PathBuf> = real.into_iter().map(|(checkout, _)| checkout).collect();
        let beside = tokio::task::spawn_blocking(move || only_links_beside(&root, &real));
        beside.await.unwrap_or(false)
    }
}
