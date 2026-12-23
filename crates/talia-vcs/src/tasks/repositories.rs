//! The repositories of a project: those found inside its folder and those
//! someone added (`WorkspaceFolders.projectFolders`).

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use talia_contracts::ProjectTrackedFolder;

use super::{Folder, Operation, TaskError, store};
use crate::feature::Services;
use crate::{records, scan};

/// `PROJECT_TRACKED_FOLDERS_MAX`.
const MOST_FOLDERS: usize = 128;

/// Git needs a gitfile or a `.git` folder with `HEAD`; tools can leave just
/// `.git/info/exclude`.
pub(crate) fn is_repository(folder: &Path) -> bool {
    let entry = folder.join(".git");
    match std::fs::metadata(&entry) {
        Ok(found) => !found.is_dir() || entry.join("HEAD").exists(),
        Err(_) => false,
    }
}

/// Something is there that a worktree may not be put over.
pub(crate) fn occupied(target: &Path) -> bool {
    // A link counts even to an empty folder: git would write through it.
    let Ok(found) = std::fs::symlink_metadata(target) else {
        return false;
    };
    !found.is_dir()
        || std::fs::read_dir(target).map_or(true, |mut entries| entries.next().is_some())
}

/// The repository that pins a submodule owns its checkout, so it never gets a
/// worktree of its own.
pub(crate) fn is_submodule(folder: &Path) -> bool {
    let owner = folder.ancestors().skip(1).find(|it| is_repository(it));
    owner.is_some_and(|owner| {
        let relative = folder.strip_prefix(owner).unwrap_or(folder);
        scan::declared_submodules(owner).contains(&relative.to_string_lossy().into_owned())
    })
}

/// What `t3.json` in the project folder says, when it can be read.
pub(crate) fn project_file(project_root: &Path) -> Option<talia_git::ProjectRepositories> {
    let text = std::fs::read_to_string(project_root.join("t3.json")).ok()?;
    talia_git::project_repositories(&text)
}

/// The repositories inside the project folder now, and the first place that
/// could not be looked at.
fn discovered(root: &Path) -> (Vec<(PathBuf, String)>, Option<PathBuf>) {
    let ignored: Vec<PathBuf> = project_file(root)
        .map(|file| file.ignored)
        .unwrap_or_default()
        .iter()
        .map(|entry| talia_git::resolve_path(root, entry))
        .collect();
    let is_ignored = |folder: &Path| ignored.iter().any(|it| folder.starts_with(it));
    // Everything the scan could find would be dropped.
    if is_ignored(root) {
        return (Vec::new(), None);
    }
    let mut unread = scan::Unread::default();
    // Uncapped: what is dropped below must not use up the room.
    let Ok(found) = scan::scan_all(root, &mut unread) else {
        return (Vec::new(), Some(root.to_owned()));
    };
    let real_root = scan::real(root);
    let inside = found
        .folders
        .into_iter()
        .filter(|folder| folder.is_repository && !is_ignored(&folder.path))
        // A link to a repository elsewhere is not inside the project, and a
        // worktree that a workspace file lists follows another repository.
        .filter(|folder| {
            let real = scan::real(&folder.path);
            let git = std::fs::metadata(folder.path.join(".git"));
            real != real_root
                && real.starts_with(&real_root)
                && git.is_ok_and(|git| scan::owns_history(&folder.path, &git, &mut unread))
        })
        .map(|folder| (folder.path, folder.name))
        .collect();
    (inside, unread.0.into_iter().find(|it| !is_ignored(it)))
}

fn tracked(path: String, name: String, found: bool) -> Option<ProjectTrackedFolder> {
    Some(ProjectTrackedFolder {
        path: path.try_into().ok()?,
        name: name.try_into().ok()?,
        discovered: found.then_some(Some(true)),
    })
}

/// The repositories found inside the project folder now, read from disk
/// (`discoverFolders`).
pub async fn discover_folders(project_root: &str) -> Vec<ProjectTrackedFolder> {
    let root = PathBuf::from(project_root);
    let found = tokio::task::spawn_blocking(move || discovered(&root));
    let (found, _) = found.await.unwrap_or_default();
    found
        .into_iter()
        .filter_map(|(path, name)| tracked(path.to_string_lossy().into_owned(), name, true))
        .collect()
}

/// What was found, then what someone added (`mergeProjectFolders`).
pub fn merge_project_folders(
    found: Vec<ProjectTrackedFolder>,
    stored: Vec<ProjectTrackedFolder>,
) -> Vec<ProjectTrackedFolder> {
    let paths: HashSet<&str> = found.iter().map(|folder| folder.path.as_str()).collect();
    let added: Vec<ProjectTrackedFolder> = stored
        .into_iter()
        .filter(|folder| folder.discovered != Some(Some(true)))
        .filter(|folder| !paths.contains(folder.path.as_str()))
        .take(MOST_FOLDERS)
        .collect();
    let room = MOST_FOLDERS.saturating_sub(added.len());
    found.into_iter().take(room).chain(added).collect()
}

/// Every folder a project works in besides its own: what is found inside it
/// now, then what someone added. Read from disk each time.
pub async fn project_folders(
    project_root: &str,
    stored: Vec<ProjectTrackedFolder>,
) -> Vec<ProjectTrackedFolder> {
    merge_project_folders(discover_folders(project_root).await, stored)
}

/// A project's folder could not be looked through; it names where.
#[derive(Debug, thiserror::Error)]
#[error("Could not look for repositories in {}.", .0.display())]
pub struct Unscanned(pub PathBuf);

/// As [`project_folders`], the path and name of every one: none is left out
/// for the number of them, and a place that cannot be looked at is an error.
/// For what must not miss a repository, such as moving a thread away.
pub async fn every_project_folder(
    project_root: &str,
    stored: Vec<ProjectTrackedFolder>,
) -> Result<Vec<(PathBuf, String)>, Unscanned> {
    let root = PathBuf::from(project_root);
    let found = tokio::task::spawn_blocking({
        let root = root.clone();
        move || discovered(&root)
    });
    let (mut folders, unread) = found.await.map_err(|_| Unscanned(root))?;
    if let Some(unread) = unread {
        return Err(Unscanned(unread));
    }
    let known: HashSet<PathBuf> = folders.iter().map(|(path, _)| path.clone()).collect();
    let added = stored
        .into_iter()
        .filter(|folder| folder.discovered != Some(Some(true)))
        .map(|folder| (PathBuf::from(folder.path.as_str()), folder.name.to_string()))
        .filter(|(path, _)| !known.contains(path));
    folders.extend(added);
    Ok(folders)
}

impl Services {
    /// The folder without the ignored dependencies whose worktree a package
    /// manager replaced with its own clone, and its record forgets them: the
    /// thread goes on without them, unless a person tracks the repository by
    /// hand (`TaskFolders.restore`). What is on disk is not touched.
    pub(crate) async fn without_replaced_clones(
        &self,
        folder: &Folder,
    ) -> Result<Folder, TaskError> {
        let root = Path::new(&folder.project_root);
        let ignored: Vec<PathBuf> = project_file(root)
            .map(|file| file.ignored)
            .unwrap_or_default()
            .iter()
            .map(|entry| talia_git::resolve_path(root, entry))
            .collect();
        let mut cloned = Vec::new();
        for repository in &folder.repositories {
            let source = Path::new(&repository.repository_path);
            let worktree = Path::new(&repository.worktree_path);
            if ignored.iter().any(|it| source.starts_with(it))
                && source.starts_with(root)
                && worktree.starts_with(&folder.project_path)
                && tokio::fs::symlink_metadata(worktree.join(".git"))
                    .await
                    .is_ok_and(|it| it.is_dir())
            {
                cloned.push(repository.repository_path.clone());
            }
        }
        let mut kept = folder.clone();
        if cloned.is_empty() {
            return Ok(kept);
        }
        let failed = |detail: String| TaskError::new(Operation::Create, detail);
        let tracked = records::tracked_folders(&self.store, &folder.project_id).await;
        let tracked = tracked
            .map_err(|error| failed(error.to_string()))?
            .ok_or_else(|| failed("Could not read the project".to_owned()))?;
        let by_hand: Vec<PathBuf> = tracked
            .iter()
            .filter(|it| it.discovered != Some(Some(true)))
            .map(|it| talia_git::resolve_path(Path::new(it.path.as_str()), ""))
            .collect();
        cloned.retain(|source| !by_hand.contains(&talia_git::resolve_path(Path::new(source), "")));
        if !cloned.is_empty() {
            kept.repositories
                .retain(|it| !cloned.contains(&it.repository_path));
            store::put(&self.store, &kept, self.env.now().to_string()).await?;
        }
        Ok(kept)
    }
}
