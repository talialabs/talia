//! What a new task folder will hold, decided before anything is made
//! (`TaskFolders.plan`).

use std::path::{Path, PathBuf};

use super::repositories::{is_repository, is_submodule, project_file, project_folders};
use super::{Operation, TaskError, absolute, failed, store};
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
    /// The default ones are all of them, however many.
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

/// Refuses a worktree of a plain folder that would hold none of its
/// repositories (`requireSomeRepository`).
pub(crate) fn require_some_repository(plan: Option<&Plan>) -> Result<(), String> {
    let Some(plan) = plan else { return Ok(()) };
    let fine = plan.project_is_repository
        || plan.lays_out_folder
        || !plan.repositories.is_empty()
        || plan.tracked.is_empty();
    if fine {
        return Ok(());
    }
    let tracked = plan.tracked.len();
    Err(if tracked > DEFAULT_REPOSITORIES_MAX {
        format!(
            "The project tracks {tracked} repositories, more than the {DEFAULT_REPOSITORIES_MAX} a worktree gets by default, so the worktree would hold none of them."
        )
    } else {
        "None of the project's repositories can get a worktree, so the worktree would hold none of them.".to_owned()
    })
}

impl Services {
    /// The plan with every repository, for an agent that cannot name them.
    pub(crate) async fn plan_every_repository(
        &self,
        project_id: &str,
    ) -> Result<Option<Plan>, TaskError> {
        let every = Chosen {
            uncapped: true,
            ..Chosen::default()
        };
        self.plan_task_folder(project_id, every).await
    }

    /// The repositories that the worktree of a delegated task names
    /// (`childWorktreeRepositories`): those of the parent's task folder, else
    /// all of them when the launch would take none. An error is what to say.
    pub(crate) async fn child_repositories(
        &self,
        project_id: &str,
        worktree: Option<&str>,
    ) -> Result<Option<Vec<String>>, String> {
        let detail = |error: TaskError| error.detail;
        let parent = match worktree {
            Some(path) => store::find_containing(&self.store, path)
                .await
                .map_err(detail)?,
            None => None,
        };
        if let Some(parent) = parent {
            let paths: Vec<String> = parent
                .repositories
                .into_iter()
                .map(|it| it.repository_path)
                .collect();
            let asked = Chosen {
                repositories: Some(&paths),
                ..Chosen::default()
            };
            let plan = self.plan_task_folder(project_id, asked).await;
            require_some_repository(plan.map_err(detail)?.as_ref())?;
            return Ok(Some(paths));
        }
        let plan = self.plan_every_repository(project_id).await;
        let plan = plan.map_err(detail)?;
        require_some_repository(plan.as_ref())?;
        // A layout command picks its own checkouts from an empty selection.
        let past = plan.filter(|plan| {
            !plan.lays_out_folder && plan.repositories.len() > DEFAULT_REPOSITORIES_MAX
        });
        Ok(past.map(|plan| plan.repositories.into_iter().map(|it| it.path).collect()))
    }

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
                if eligible.len() > DEFAULT_REPOSITORIES_MAX && !chosen.uncapped {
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
