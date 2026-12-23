//! Checks out again what is gone of a task folder (`TaskFolders.restore` and
//! `restoreMissingWorktree.ts`). One repository's worktree can be missing while
//! the thread's own folder is there. The project's layout command goes first,
//! where it may run; what is still gone then comes back as plain checkouts.

use std::path::{Path, PathBuf};

use talia_git::GitDriver;

use crate::feature::Services;
use crate::restore::{RestoreError, exists_or, forget, holds_only_leftovers, submodules_mark};
use crate::tasks::{Chosen, Commands, Folder, has_lock, is_gone, link_folder, remove_links, store};

/// Who needs the checkouts that are gone.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Again {
    ForTurn,
    /// Only a branch that is there is checked out, and nothing is removed for it.
    ForUndo,
}

/// Why git could not make a worktree there. Asked first: the prune before it
/// drops the registration that a folder without its `.git` can be repaired with.
async fn in_the_way(worktree: &Path) -> Option<String> {
    match tokio::fs::symlink_metadata(worktree).await {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => Some(error.to_string()),
        Ok(_) => {
            (!is_empty_folder(worktree).await).then(|| "something else is in its place".to_owned())
        }
    }
}

/// A folder with nothing in it. Not a link to one, and not when in doubt.
pub(crate) async fn is_empty_folder(folder: &Path) -> bool {
    let found = tokio::fs::symlink_metadata(folder).await;
    found.is_ok_and(|it| it.is_dir())
        && match tokio::fs::read_dir(folder).await {
            Ok(mut entries) => matches!(entries.next_entry().await, Ok(None)),
            Err(_) => false,
        }
}

async fn is_removed(worktree: &str) -> bool {
    let worktree = Path::new(worktree);
    !exists_or(worktree, true).await || holds_only_leftovers(worktree).await
}

/// The checkouts of the folder with their repositories, a holder before what is
/// inside it.
fn checkouts(folder: &Folder) -> Vec<(&str, &str)> {
    let mut all: Vec<(&str, &str)> = folder
        .repositories
        .iter()
        .map(|it| (it.repository_path.as_str(), it.worktree_path.as_str()))
        .collect();
    all.sort_by_key(|(_, worktree)| Path::new(worktree).components().count());
    if folder.project_is_worktree {
        all.insert(0, (&folder.project_root, &folder.project_path));
    }
    all
}

/// git writes the index of a new worktree once all its files are there, and
/// takes its lock off the record after that. So a lock without an index is what
/// a git leaves that was killed, or one that is still at work.
async fn is_half_checked_out(worktree: &Path) -> bool {
    let worktree = worktree.to_owned();
    let looked = tokio::task::spawn_blocking(move || {
        let file = std::fs::read_to_string(worktree.join(".git")).ok()?;
        let target = file.strip_prefix("gitdir: ")?;
        let record = worktree.join(target.trim_end_matches(['\r', '\n']));
        Some(is_gone(record.join("index")) && has_lock(&record))
    });
    looked.await.ok().flatten().unwrap_or(false)
}

/// Whether the checkout is the worktree that `repository` has at this path: git
/// records one path per worktree, and a copy elsewhere points there too.
async fn is_worktree_of(repository: &str, worktree: &str) -> bool {
    let (repository, worktree) = (PathBuf::from(repository), PathBuf::from(worktree));
    let linked = move || -> Option<bool> {
        let file = std::fs::read_to_string(worktree.join(".git")).ok()?;
        let target = file
            .strip_prefix("gitdir: ")?
            .trim_end_matches(['\r', '\n']);
        let git_dir = std::fs::canonicalize(worktree.join(target)).ok()?;
        let registered = std::fs::read_to_string(git_dir.join("gitdir")).ok()?;
        let registered = git_dir.join(registered.trim());
        let same_place = std::fs::canonicalize(registered.parent()?).ok()?
            == std::fs::canonicalize(&worktree).ok()?;
        let common = std::fs::read_to_string(git_dir.join("commondir")).ok()?;
        let common = std::fs::canonicalize(git_dir.join(common.trim())).ok()?;
        let own = repository.join(".git");
        // The repository may itself be a linked worktree.
        let own = match std::fs::read_to_string(&own) {
            Ok(file) => {
                let dir = repository.join(file.strip_prefix("gitdir: ")?.trim_end());
                match std::fs::read_to_string(dir.join("commondir")) {
                    Ok(common) => dir.join(common.trim()),
                    Err(_) => dir,
                }
            }
            Err(_) => own,
        };
        Some(same_place && std::fs::canonicalize(own).ok()? == common)
    };
    let looked = tokio::task::spawn_blocking(linked).await;
    looked.ok().flatten().unwrap_or(false)
}

impl Services {
    /// The task folder that holds `worktree`.
    pub(crate) async fn task_over(&self, worktree: &str) -> Option<Folder> {
        let real = crate::broadcaster::real_folder(worktree).await;
        for path in [worktree, &real] {
            match store::find_containing(&self.store, path).await {
                Ok(None) => {}
                Ok(found) => return found,
                Err(error) => tracing::warn!(%error, "could not read the folders of tasks"),
            }
        }
        None
    }

    /// What of the folder is gone or holds only leftovers
    /// (`findRemovedWorktree`).
    pub(crate) async fn removed_of_task(&self, folder: &Folder) -> Option<String> {
        // A project folder that is no checkout may hold only links.
        if !folder.project_is_worktree && !exists_or(Path::new(&folder.project_path), true).await {
            return Some(folder.project_path.clone());
        }
        for (_, worktree) in checkouts(folder) {
            if is_removed(worktree).await {
                return Some(worktree.to_owned());
            }
        }
        None
    }

    /// Makes what is missing again. True when the thread's own folder was, whose
    /// setup then has to run again.
    pub(crate) async fn restore_task(
        &self,
        folder: &Folder,
        own: &str,
        branch: &str,
        commands: Commands,
        git: &GitDriver,
    ) -> Result<bool, RestoreError> {
        // An empty plain project folder lost only its repositories.
        let gone = match folder.project_is_worktree {
            true => is_removed(own).await,
            false => !exists_or(Path::new(own), true).await,
        };
        // Only in a folder that this server could have made.
        if !self.is_managed_worktree(&folder.root).await {
            if self.removed_of_task(folder).await.is_some() {
                let root = &folder.root;
                tracing::warn!(
                    root,
                    "not restoring a task folder that this server did not make"
                );
            }
            return Ok(false);
        }
        let restored = self.restore_checkouts(folder, branch, commands, git, Again::ForTurn);
        let restored = restored.await;
        // A failed repository leaves the thread's folder to set up. A plain
        // project folder has no `.git` of its own.
        let made = match folder.project_is_worktree {
            true => Path::new(own).join(".git"),
            false => PathBuf::from(own),
        };
        if restored.is_err() && gone && exists_or(&made, false).await {
            self.restores.mark_pending(Path::new(own)).await;
        }
        restored.map(|()| gone)
    }

    /// Every checkout that is gone, and the links of a plain project folder.
    /// `commands`: whether the project's own may run for the thread.
    pub(crate) async fn restore_checkouts(
        &self,
        folder: &Folder,
        branch: &str,
        commands: Commands,
        git: &GitDriver,
        again: Again,
    ) -> Result<(), RestoreError> {
        let failed = |path: &str, detail: String| RestoreError::Failed {
            branch: branch.to_owned(),
            path: path.to_owned(),
            source: talia_kernel::cause(detail),
        };
        let kept = self.without_replaced_clones(folder).await;
        let folder = &kept.map_err(|error| failed(&folder.root, error.detail))?;
        let project = Path::new(&folder.project_path);
        let mut is_all_there = exists_or(project, true).await;
        for repository in &folder.repositories {
            is_all_there &= exists_or(Path::new(&repository.worktree_path), true).await;
        }
        if !is_all_there {
            let laid_out = self.lay_out_again(folder, branch, commands, git.cancel());
            let laid_out = laid_out.await;
            // Says why: only the person can settle what was not taken back.
            laid_out.map_err(|error| RestoreError::NotSaved {
                branch: branch.to_owned(),
                path: folder.root.clone(),
                source: talia_kernel::cause(error),
            })?;
            // Stopped while the command waited or ran: nothing else is made.
            if git.cancel().is_cancelled() {
                return Err(failed(&folder.root, "stopped".to_owned()));
            }
        }
        if !folder.project_is_worktree && !exists_or(project, true).await {
            let plan = self.plan_task_folder(&folder.project_id, Chosen::default());
            let plan = plan.await;
            let plan = plan.map_err(|error| failed(&folder.project_path, error.detail))?;
            // A recorded repository that is tracked no more still gets its
            // worktree, never a link.
            let tracked: Vec<PathBuf> = plan
                .into_iter()
                .flat_map(|plan| plan.tracked)
                .chain(
                    folder
                        .repositories
                        .iter()
                        .map(|it| it.repository_path.clone()),
                )
                .map(PathBuf::from)
                .collect();
            let (source, target) = (PathBuf::from(&folder.project_root), project.to_owned());
            let linked = tokio::task::spawn_blocking(move || {
                let was_there = target.symlink_metadata().is_ok();
                let linked = link_folder(&source, &target, &tracked);
                // Half a folder would count as there the next time.
                if linked.is_err() && !was_there {
                    remove_links(&target);
                }
                linked
            });
            let linked = linked.await.map_err(std::io::Error::other);
            let linked = linked.and_then(|linked| linked);
            linked.map_err(|error| failed(&folder.project_path, error.to_string()))?;
        }
        for (repository, worktree) in checkouts(folder) {
            let at = Path::new(worktree);
            if exists_or(&at.join(".git"), false).await {
                // Another checkout in its place is not the thread's: resuming
                // there would work on it.
                if is_worktree_of(repository, worktree).await {
                    if !is_half_checked_out(at).await {
                        continue;
                    }
                    let why = format!(
                        "git did not finish checking it out. Move what is yours out of it, then `git -C {repository} worktree remove -f -f {worktree}` removes it, and the next message makes it again. If git is still at work there, wait for it."
                    );
                    return Err(RestoreError::NotSaved {
                        branch: branch.to_owned(),
                        path: worktree.to_owned(),
                        source: talia_kernel::cause(why),
                    });
                }
                let inside = at.strip_prefix(project).ok();
                let inside = inside.map_or(worktree.to_owned(), |it| it.display().to_string());
                return Err(RestoreError::Blocked { folder: inside });
            }
            tracing::warn!(worktree, branch, "recreating a missing worktree");
            match again {
                Again::ForTurn => {
                    self.check_out_again(Path::new(repository), at, branch, git)
                        .await?;
                }
                Again::ForUndo => {
                    if let Some(why) = in_the_way(at).await {
                        return Err(failed(worktree, why));
                    }
                    let made = async {
                        let can = self.can_check_out(repository, worktree, branch, git);
                        can.await?;
                        let made = self.check_out_branch(repository, worktree, branch, git);
                        made.await
                    };
                    made.await
                        .map_err(|error| failed(worktree, error.to_string()))?;
                }
            }
        }
        if again == Again::ForUndo {
            return Ok(());
        }
        // What an earlier attempt left without its submodules.
        for (repository, worktree) in checkouts(folder) {
            let mark = submodules_mark(Path::new(worktree));
            if let Some(mark) = mark
                && exists_or(&mark, false).await
            {
                let settings = self.worktree_settings(repository).await;
                let filled = git.update_worktree_submodules(Path::new(worktree), &settings);
                let filled = filled.await;
                filled.map_err(|error| failed(worktree, error.to_string()))?;
                let forgotten = forget(&mark).await;
                forgotten.map_err(|error| failed(worktree, error.to_string()))?;
            }
        }
        Ok(())
    }
}
