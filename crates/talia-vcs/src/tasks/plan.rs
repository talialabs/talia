//! What a new task folder will hold, decided before anything is made
//! (`TaskFolders.plan`).

use std::path::{Path, PathBuf};

use super::repositories::{is_repository, is_submodule, project_file, project_folders};
use super::{Operation, TaskError, absolute, failed};
use crate::feature::Services;
use crate::records;

/// `TASK_FOLDER_DEFAULT_REPOSITORIES_MAX`.
pub(crate) const DEFAULT_REPOSITORIES_MAX: usize = 8;

#[derive(Clone, Debug)]
pub(crate) struct Tracked {
    pub name: String,
    pub path: String,
}

#[derive(Clone, Debug)]
pub(crate) struct Plan {
    pub project_id: String,
    pub project_root: String,
    pub project_is_repository: bool,
    pub anchor: String,
    /// The repositories that get a worktree.
    pub repositories: Vec<Tracked>,
    /// Those of them that nobody chose: one that fails is left out.
    pub optional: Vec<String>,
    /// Every repository of the project. None is linked into a plain folder.
    pub tracked: Vec<String>,
    /// `worktreeLayout.create` makes the checkouts.
    pub lays_out_folder: bool,
}

/// What a launch says about repositories.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Chosen<'a> {
    /// `None` takes the default ones.
    pub repositories: Option<&'a [String]>,
    /// The chosen ones may be left out when they fail, as default ones.
    pub discovered_optional: bool,
    /// The default takes every repository, however many.
    pub uncapped: bool,
}

/// The deepest folder that holds the project and every repository.
fn anchor<'a>(project_root: &Path, repositories: impl Iterator<Item = &'a str>) -> PathBuf {
    let mut anchor = project_root.to_owned();
    for repository in repositories {
        while !Path::new(repository).starts_with(&anchor) && anchor.pop() {}
    }
    anchor
}

impl Services {
    /// `None` when the project has no repositories beside its own: its
    /// worktree is then a single checkout.
    pub(crate) async fn plan_task_folder(
        &self,
        id: &str,
        chosen: Chosen<'_>,
    ) -> Result<Option<Plan>, TaskError> {
        let unread = failed(Operation::Plan, "Could not read the project");
        let project = records::project(&self.store, id).await.map_err(&unread)?;
        let project = project.ok_or_else(|| {
            TaskError::new(Operation::Plan, format!("Project {id} was not found."))
        })?;
        let stored = records::tracked_folders(&self.store, id)
            .await
            .map_err(&unread)?
            .unwrap_or_default();
        let project_root = absolute(&project.workspace_root)
            .to_string_lossy()
            .into_owned();
        let folders = project_folders(&project_root, stored).await;
        let classified: Vec<(Tracked, bool, bool, bool)> = folders
            .iter()
            .map(|folder| {
                let path = absolute(folder.path.as_str());
                let discovered = folder.discovered == Some(Some(true));
                (
                    Tracked {
                        name: folder.name.to_string(),
                        path: path.to_string_lossy().into_owned(),
                    },
                    is_repository(&path),
                    is_submodule(&path),
                    discovered,
                )
            })
            .collect();
        let tracked: Vec<(Tracked, bool)> = classified
            .iter()
            .filter(|(folder, git, submodule, _)| {
                *git && !*submodule && folder.path != project_root
            })
            .map(|(folder, _, _, discovered)| (folder.clone(), *discovered))
            .collect();
        let layout = project_file(Path::new(&project_root)).and_then(|file| file.create);
        let asked = chosen.repositories.map_or(0, <[String]>::len);
        if tracked.is_empty() && asked == 0 && layout.is_none() {
            return Ok(None);
        }
        let (repositories, optional) = match chosen.repositories {
            None => {
                // Counted after those without a commit go, as clients count.
                let mut eligible = Vec::new();
                for (folder, discovered) in &tracked {
                    if self.has_commits(&folder.path).await {
                        eligible.push((folder.clone(), *discovered));
                    }
                }
                if !chosen.uncapped && eligible.len() > DEFAULT_REPOSITORIES_MAX {
                    eligible.clear();
                }
                let optional = eligible
                    .iter()
                    .filter(|(_, discovered)| *discovered)
                    .map(|(folder, _)| folder.path.clone())
                    .collect();
                let repositories = eligible.into_iter().map(|(folder, _)| folder);
                (repositories.collect(), optional)
            }
            Some(requested) => {
                let mut selected: Vec<(Tracked, bool)> = Vec::new();
                for path in requested {
                    let wanted = absolute(path).to_string_lossy().into_owned();
                    let found = classified.iter().find(|(it, ..)| it.path == wanted);
                    // A submodule comes with its repository's worktree.
                    if found.is_some_and(|(_, _, submodule, _)| *submodule) {
                        continue;
                    }
                    let refused = |detail: String| TaskError::new(Operation::Plan, detail);
                    let Some((folder, git, _, discovered)) = found else {
                        return Err(refused(format!(
                            "\"{path}\" is not a tracked folder of project \"{}\".",
                            project.title
                        )));
                    };
                    if !git || folder.path == project_root {
                        return Err(refused(format!(
                            "\"{path}\" is not a Git repository, so it cannot get a worktree."
                        )));
                    }
                    if !selected.iter().any(|(it, _)| it.path == folder.path) {
                        selected.push((folder.clone(), *discovered));
                    }
                }
                let mut repositories = Vec::new();
                let mut optional = Vec::new();
                for (folder, discovered) in selected {
                    if !self.has_commits(&folder.path).await {
                        continue;
                    }
                    if chosen.discovered_optional && discovered {
                        optional.push(folder.path.clone());
                    }
                    repositories.push(folder);
                }
                (repositories, optional)
            }
        };
        let tracked: Vec<String> = tracked.into_iter().map(|(folder, _)| folder.path).collect();
        let anchor = anchor(Path::new(&project_root), tracked.iter().map(String::as_str));
        Ok(Some(Plan {
            project_id: project.project_id,
            project_is_repository: is_repository(Path::new(&project_root)),
            anchor: anchor.to_string_lossy().into_owned(),
            project_root,
            repositories,
            optional,
            tracked,
            lays_out_folder: layout.is_some(),
        }))
    }

    /// A repository with no commit has nothing to branch from.
    async fn has_commits(&self, folder: &str) -> bool {
        let git = &self.workflow.git;
        git.has_commit(Path::new(folder), "HEAD")
            .await
            .unwrap_or(true)
    }
}
