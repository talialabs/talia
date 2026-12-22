//! Whether a checkout may be moved (`git/sharedCheckoutGuard.ts`): switching
//! its branch moves every thread that works in it, in the middle of a turn too.

use std::collections::{BTreeMap, HashSet};
use std::path::Path;

use talia_store::Store;

use crate::broadcaster::real_folder;
use crate::error::{Result, VcsError};
use crate::records::{self, ActiveThread, ProjectPlace};
use crate::tasks::{project_folders, store::find_containing};
use crate::workflow::Workflow;

/// The folders that are the checkout, as named and as they really are.
struct Checkout<'a> {
    workflow: &'a Workflow,
    paths: Vec<String>,
    /// The top of its repository, if there is one.
    roots: Vec<String>,
    /// The project folder of the task folder it is in, which a thread there has
    /// as its worktree. It is beside the checkout or above it.
    task_projects: Vec<String>,
}

fn is_one_of(folder: &str, paths: &[String]) -> bool {
    paths
        .iter()
        .any(|path| Path::new(folder) == Path::new(path))
}

fn is_strictly_in(folder: &str, parent: &str) -> bool {
    let (folder, parent) = (Path::new(folder), Path::new(parent));
    folder != parent && folder.starts_with(parent)
}

async fn task_projects(store: &Store, checkout: &[String]) -> Vec<String> {
    let mut projects = Vec::new();
    for path in checkout {
        let found = find_containing(store, path).await.unwrap_or_else(|error| {
            tracing::warn!(%error, "could not read the task folders");
            None
        });
        let Some(folder) = found else { continue };
        if !projects.contains(&folder.project_path) {
            projects.push(real_folder(&folder.project_path).await);
            projects.push(folder.project_path);
        }
    }
    projects
}

impl Checkout<'_> {
    async fn find<'a>(store: &Store, workflow: &'a Workflow, cwd: &str) -> Checkout<'a> {
        let roots = match workflow.root(cwd).await {
            Some(root) => vec![real_folder(&root).await, root],
            None => Vec::new(),
        };
        let mut paths = vec![cwd.to_owned(), real_folder(cwd).await];
        paths.extend(roots.iter().cloned());
        Checkout {
            workflow,
            task_projects: task_projects(store, &paths).await,
            paths,
            roots,
        }
    }

    /// Whether `folder` is inside the checkout and not a repository of its own.
    async fn holds(&self, folder: &str) -> bool {
        if !self.roots.iter().any(|root| is_strictly_in(folder, root)) {
            return false;
        }
        match self.workflow.root(folder).await {
            Some(root) => {
                is_one_of(&root, &self.roots) || is_one_of(&real_folder(&root).await, &self.roots)
            }
            None => false,
        }
    }

    async fn is_worktree(&self, worktree: &str) -> bool {
        let is_its =
            |folder: &str| is_one_of(folder, &self.paths) || is_one_of(folder, &self.task_projects);
        if is_its(worktree) {
            return true;
        }
        let real = real_folder(worktree).await;
        is_its(&real) || self.holds(&real).await
    }

    /// Whether the checkout is a repository in the project's folder that the
    /// project does not list yet, say one just cloned. `real` begins with where
    /// the project's folder really is.
    async fn is_new_in(&self, project: &ProjectPlace, real: &[String]) -> bool {
        let named = std::iter::once(&project.workspace_root);
        let mut projects = named.chain(real.first());
        let holds = |project: &String| self.roots.iter().any(|root| is_strictly_in(root, project));
        if !projects.any(holds) {
            return false;
        }
        for folder in project_folders(&project.workspace_root, Vec::new()).await {
            let folder = folder.path.as_str();
            if is_one_of(folder, &self.paths) || is_one_of(&real_folder(folder).await, &self.paths)
            {
                return true;
            }
        }
        false
    }

    async fn is_project(&self, project: &ProjectPlace) -> bool {
        let folders = std::iter::once(&project.workspace_root).chain(&project.tracked_folders);
        let mut real = Vec::new();
        for folder in folders {
            if is_one_of(folder, &self.paths) {
                return true;
            }
            real.push(real_folder(folder).await);
        }
        if real.iter().any(|folder| is_one_of(folder, &self.paths)) {
            return true;
        }
        if self.is_new_in(project, &real).await {
            return true;
        }
        for folder in &real {
            if self.holds(folder).await {
                return true;
            }
        }
        false
    }
}

async fn read(store: &Store) -> talia_store::Result<Vec<(ActiveThread, Option<ProjectPlace>)>> {
    let threads = records::active_threads(store).await?;
    if threads.is_empty() {
        return Ok(Vec::new());
    }
    let projects = records::projects(store).await?;
    let with_project = |thread: ActiveThread| {
        let project = projects.get(&thread.project_id).cloned();
        (thread, project)
    };
    Ok(threads.into_iter().map(with_project).collect())
}

fn describe(titles: &[String]) -> String {
    let quoted: Vec<String> = titles.iter().map(|title| format!("'{title}'")).collect();
    let names = match quoted.as_slice() {
        [first, second, rest @ ..] if !rest.is_empty() => {
            format!("{first}, {second} and {} more", rest.len())
        }
        few => few.join(" and "),
    };
    let (are, them) = if quoted.len() == 1 {
        ("is", "it")
    } else {
        ("are", "them")
    };
    format!(
        "{names} {are} still working in this checkout. Wait for {them} to finish, or use a worktree for a separate branch."
    )
}

/// Refuses while a run works in the checkout of `cwd` (`assertCheckoutIdle`).
/// If the database cannot say, nothing is refused.
pub(crate) async fn assert_checkout_idle(
    store: &Store,
    workflow: &Workflow,
    operation: &str,
    cwd: &str,
) -> Result<()> {
    let active = read(store).await.unwrap_or_else(|error| {
        tracing::warn!(%error, "could not read which threads work");
        Vec::new()
    });
    if active.is_empty() {
        return Ok(());
    }
    let checkout = Checkout::find(store, workflow, cwd).await;
    let mut known: BTreeMap<String, bool> = BTreeMap::new();
    let mut seen = HashSet::new();
    let mut titles = Vec::new();
    for (thread, project) in active {
        let key = thread.worktree_path.clone();
        let key = key.unwrap_or_else(|| format!("project:{}", thread.project_id));
        let busy = match known.get(&key) {
            Some(busy) => *busy,
            None => {
                let busy = match (&thread.worktree_path, &project) {
                    (Some(worktree), _) => checkout.is_worktree(worktree).await,
                    (None, Some(project)) => checkout.is_project(project).await,
                    (None, None) => false,
                };
                known.insert(key, busy);
                busy
            }
        };
        if busy && seen.insert(thread.thread_id) {
            titles.push(thread.title);
        }
    }
    if titles.is_empty() {
        return Ok(());
    }
    Err(VcsError::command(
        operation,
        "git checkout",
        cwd,
        &describe(&titles),
    ))
}

#[cfg(test)]
mod tests {
    use super::describe;

    #[test]
    fn names_at_most_two_threads() {
        let said = |titles: &[&str]| {
            let titles: Vec<String> = titles.iter().map(|title| (*title).to_owned()).collect();
            describe(&titles)
        };
        assert_eq!(
            said(&["A"]),
            "'A' is still working in this checkout. Wait for it to finish, or use a worktree for a separate branch."
        );
        assert!(said(&["A", "B"]).starts_with("'A' and 'B' are still working"));
        assert!(said(&["A", "B", "C", "D"]).starts_with("'A', 'B' and 2 more are still working"));
        assert!(said(&["A", "B"]).contains("Wait for them to finish"));
    }
}
