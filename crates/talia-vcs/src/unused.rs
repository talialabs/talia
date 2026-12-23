//! Folders among the server's worktrees that no thread has
//! (`reportOrphanWorktrees` in `storageCleanup.ts`). They are told to the user
//! and never removed: nothing here says whose they are.

use std::collections::{BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use talia_git::is_aside;
use talia_kernel::{Cause, UnusedFolder, cause};

use crate::broadcaster::real_folder;
use crate::feature::Services;
use crate::measure::measure;
use crate::records;
use crate::undo::set_aside;

/// A worktree is made before its thread has it.
const GRACE: Duration = Duration::from_secs(60 * 60);

const PLAIN: &str = "No thread uses this folder, and it isn't a git worktree";
/// Of what [`is_aside`]: nothing deletes it if git cannot say that all of it is known.
const ASIDE: &str = "A removal that was interrupted moved these files here. Some may exist nowhere else, so look before you delete them";
const SET_ASIDE: &str = "An undo moved these files out of its way. Some may exist nowhere else, so look before you delete them";

/// What to say of files of the user that the server moved out of the way.
fn moved_by_server(folder: &Path) -> Option<&'static str> {
    let is_of_undo = || set_aside(folder).is_some();
    let of_removal = is_aside(folder).then_some(ASIDE);
    of_removal.or_else(|| is_of_undo().then_some(SET_ASIDE))
}

/// Folders straight below, links left out, in the order of their names.
fn folders_in(parent: &Path) -> Vec<PathBuf> {
    let entries = std::fs::read_dir(parent).into_iter().flatten().flatten();
    let folders = entries.filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()));
    let mut folders: Vec<PathBuf> = folders.map(|entry| entry.path()).collect();
    folders.sort();
    folders
}

/// `<root>/<repository>/<branch>`, or a worktree straight below the root. What
/// a project of the user's has there is the user's (`is_theirs`). With whether
/// it is a repository.
fn candidates(root: &Path, is_theirs: impl Fn(&Path) -> bool) -> Vec<(PathBuf, bool)> {
    let mut found = Vec::new();
    for folder in folders_in(root) {
        if is_theirs(&folder) {
            continue;
        }
        if moved_by_server(&folder).is_some() {
            found.push((folder, true));
            continue;
        }
        let git = folder.join(".git");
        if git.exists() {
            // A repository of its own has nothing of the server's.
            found.extend(git.is_file().then_some((folder, true)));
            continue;
        }
        let below = folders_in(&folder).into_iter();
        found.extend(
            below
                .filter(|it| !is_theirs(it))
                .map(|it| (it.clone(), it.join(".git").exists())),
        );
    }
    found
}

/// Such folders beside these worktrees, however deep in one of the roots they lie.
fn moved_beside(worktrees: &[PathBuf], roots: &[PathBuf]) -> Vec<PathBuf> {
    let parents: BTreeSet<&Path> = { worktrees.iter().filter_map(|it| it.parent()) }
        .filter(|parent| roots.iter().any(|root| parent.starts_with(root)))
        .collect();
    let beside = parents.into_iter().flat_map(folders_in);
    beside.filter(|it| moved_by_server(it).is_some()).collect()
}

impl Services {
    pub(crate) async fn unused_folders(&self) -> Result<Vec<UnusedFolder>, Cause> {
        let mut used = Vec::new();
        for path in records::worktrees_ever(&self.store).await.map_err(cause)? {
            used.push(PathBuf::from(real_folder(&path).await));
            used.push(path.into());
        }
        let mut projects: Vec<PathBuf> = Vec::new();
        for project in records::projects(&self.store)
            .await
            .map_err(cause)?
            .into_values()
        {
            projects.push(real_folder(&project.workspace_root).await.into());
        }
        let worktrees = used.clone();
        used.extend(projects.iter().cloned());

        let mut roots = self.own_worktree_roots().await;
        roots.extend(self.named_worktree_roots().await);
        let mut listed: Vec<(PathBuf, bool)> = Vec::new();
        for root in roots.clone() {
            let projects = projects.clone();
            let below = tokio::task::spawn_blocking(move || {
                let is_theirs = |folder: &Path| {
                    projects
                        .iter()
                        .any(|it| !root.starts_with(it) && folder.starts_with(it))
                };
                candidates(&root, is_theirs)
            });
            listed.extend(below.await.map_err(cause)?);
        }
        let mut folders = self.with_nested(listed, &projects).await;
        // An undo works there too. The rest there is that server's.
        roots.extend(self.imported_worktree_roots().await);
        let beside = tokio::task::spawn_blocking(move || moved_beside(&worktrees, &roots));
        let beside = beside.await.map_err(cause)?.into_iter();
        folders.extend(beside.map(|folder| (folder, PLAIN)));
        if let Some(scratch) = self.scratch_root().await {
            let below = tokio::task::spawn_blocking(move || folders_in(&scratch));
            let below = below.await.map_err(cause)?.into_iter();
            folders.extend(below.map(|folder| (folder, "No thread uses this folder")));
        }

        let mut unused: Vec<UnusedFolder> = Vec::new();
        let now = Duration::from_millis(self.env.clock.now_millis().unsigned_abs());
        for (folder, reason) in folders {
            let in_use = |it: &PathBuf| it.starts_with(&folder) || folder.starts_with(it);
            let modified = tokio::fs::metadata(&folder).await;
            let modified = modified.and_then(|found| found.modified()).ok();
            let age = modified
                .and_then(|at| at.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|at| now.saturating_sub(at));
            let path = folder.to_string_lossy().into_owned();
            if used.iter().any(in_use)
                || age.is_none_or(|age| age < GRACE)
                || unused.iter().any(|it| it.path == path)
            {
                continue;
            }
            let measured = measure(&folder).await;
            let kind = move || {
                let is_linked = folder.join(".git").is_file();
                moved_by_server(&folder).or(is_linked.then_some("No thread uses this worktree"))
            };
            let kind = tokio::task::spawn_blocking(kind).await.map_err(cause)?;
            let reason = kind.unwrap_or(reason);
            unused.push(UnusedFolder {
                path,
                reason: reason.to_owned(),
                bytes: (measured.bytes > 0).then_some(measured.bytes),
            });
        }
        Ok(unused)
    }

    /// Worktrees can lie deeper in a plain folder, like `<repository>/replay/1`.
    /// The projects' git is asked for them, since such folders can be large.
    /// They are named instead of the folder.
    async fn with_nested(
        &self,
        listed: Vec<(PathBuf, bool)>,
        projects: &[PathBuf],
    ) -> Vec<(PathBuf, &'static str)> {
        let mut registered = Vec::new();
        if listed.iter().any(|(_, is_repository)| !is_repository) {
            let mut asked = HashSet::new();
            for project in projects {
                let root = project.ancestors().find(|it| it.join(".git").exists());
                if root.is_some_and(|root| asked.insert(root)) {
                    let found = self.workflow.git.list_worktree_paths(project).await;
                    registered.extend(found.unwrap_or_default());
                }
            }
        }
        let mut folders = Vec::new();
        for (folder, is_repository) in listed {
            let is_inside = |it: &&PathBuf| **it != folder && it.starts_with(&folder);
            let is_real = |it: &&PathBuf| {
                std::fs::canonicalize(it).is_ok_and(|real| real == **it)
                    && it.join(".git").is_file()
            };
            let mut nested = registered
                .iter()
                .filter(is_inside)
                .filter(is_real)
                .peekable();
            if is_repository || nested.peek().is_none() {
                folders.push((folder, PLAIN));
            } else {
                folders.extend(nested.map(|it| (it.clone(), PLAIN)));
            }
        }
        folders
    }
}
