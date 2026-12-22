//! A project named by its id or a path inside it (`resolveProject`).

use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use tokio::process::Command;

use super::{Tools, items, text};
use crate::failure::Failure;
use crate::paths;

pub(crate) struct Project {
    pub id: String,
    title: String,
    root: String,
    /// The folders added to it, not the ones found inside it.
    tracked: Vec<String>,
}

async fn all(tools: &mut Tools<'_>) -> Result<Vec<Project>, Failure> {
    let mut projects = Vec::new();
    let mut cursor = Some(json!(0));
    while let Some(at) = cursor {
        let page = tools
            .call("t3_project_list", json!({ "cursor": at, "limit": 100 }))
            .await?;
        projects.extend(items(&page, "projects").iter().map(|project| {
            Project {
                id: text(project, "id").to_owned(),
                title: text(project, "title").to_owned(),
                root: text(project, "workspaceRoot").to_owned(),
                tracked: items(project, "trackedFolders")
                    .iter()
                    .filter(|folder| {
                        folder.get("discovered").and_then(Value::as_bool) != Some(true)
                    })
                    .map(|folder| text(folder, "path").to_owned())
                    .collect(),
            }
        }));
        cursor = page
            .get("nextCursor")
            .filter(|next| !next.is_null())
            .cloned();
    }
    Ok(projects)
}

/// Whether `candidate` is `root` or inside it; both are resolved.
fn contains(root: &Path, candidate: &Path) -> bool {
    candidate.starts_with(root)
}

fn depth(root: &Path, candidate: &Path) -> usize {
    candidate
        .strip_prefix(root)
        .map_or(0, |rest| rest.components().count())
}

fn length(path: &Path) -> usize {
    path.as_os_str().len()
}

/// A registered root, links resolved.
struct Root {
    index: usize,
    path: PathBuf,
    /// Nothing is there.
    absent: bool,
}

/// The roots that contain `candidate`, the deepest first. `original` is how
/// the caller spelled it: projects can register one directory through several
/// links.
fn containing<'a>(
    roots: &'a [Root],
    projects: &[Project],
    candidate: &Path,
    original: Option<&Path>,
) -> Vec<&'a Root> {
    let spelled = |root: &Root| {
        let registered = Path::new(&projects.get(root.index)?.root);
        original
            .filter(|original| contains(&root.path, original))
            .map(|_| length(registered))
    };
    let mut found: Vec<&Root> = roots
        .iter()
        .filter(|root| contains(&root.path, candidate))
        .collect();
    found.sort_by(|left, right| {
        length(&right.path)
            .cmp(&length(&left.path))
            .then_with(|| spelled(right).unwrap_or(0).cmp(&spelled(left).unwrap_or(0)))
    });
    found
}

/// The checkouts of the git repository at `directory`, or none outside one.
async fn checkouts(directory: &Path) -> Vec<PathBuf> {
    let list = |nul: bool| {
        let mut command = Command::new("git");
        command.args(["worktree", "list", "--porcelain"]);
        if nul {
            command.arg("-z");
        }
        command
            .current_dir(directory)
            .stdin(std::process::Stdio::null());
        // A shell inside a hook or another repository must not redirect it.
        for name in [
            "GIT_DIR",
            "GIT_WORK_TREE",
            "GIT_COMMON_DIR",
            "GIT_INDEX_FILE",
            "GIT_OBJECT_DIRECTORY",
            "GIT_ALTERNATE_OBJECT_DIRECTORIES",
        ] {
            command.env_remove(name);
        }
        async move {
            let output = command.output().await.ok()?;
            output
                .status
                .success()
                .then(|| String::from_utf8_lossy(&output.stdout).into_owned())
        }
    };
    // Git before 2.36 has no -z: its lines are read as NUL records.
    let listed = match list(true).await {
        Some(listed) => listed,
        None => list(false).await.unwrap_or_default().replace('\n', "\0"),
    };
    listed
        .split("\0\0")
        .filter_map(|record| {
            let mut fields = record.split('\0');
            let first = fields.next()?.strip_prefix("worktree ")?;
            let skipped = fields.any(|field| field == "bare" || field.starts_with("prunable"));
            (!skipped).then(|| PathBuf::from(first))
        })
        .collect()
}

/// An explicitly tracked folder that holds `target` names its project.
fn by_tracked_folder(
    projects: &[Project],
    identifier: &str,
    target: &Path,
) -> Result<usize, Failure> {
    let depths: Vec<usize> = projects
        .iter()
        .map(|project| {
            project
                .tracked
                .iter()
                .map(|folder| paths::real(Path::new(folder)))
                .filter(|root| contains(root, target))
                .map(|root| length(&root))
                .max()
                .unwrap_or(0)
        })
        .collect();
    let deepest = depths.iter().copied().max().unwrap_or(0);
    let matches: Vec<usize> = (0..projects.len())
        .filter(|index| deepest > 0 && depths.get(*index) == Some(&deepest))
        .collect();
    one_of(
        projects,
        identifier,
        &matches,
        "is in a folder tracked by several projects",
    )?
    .ok_or_else(|| not_found(identifier))
}

fn one_of(
    projects: &[Project],
    identifier: &str,
    matches: &[usize],
    several: &str,
) -> Result<Option<usize>, Failure> {
    match matches {
        [] => Ok(None),
        [one] => Ok(Some(*one)),
        _ => {
            let names: Vec<String> = matches
                .iter()
                .filter_map(|index| projects.get(*index))
                .map(|project| format!("{} ({})", project.title, project.id))
                .collect();
            Err(Failure::new(format!(
                "'{identifier}' {several}: {}. Pass a project id instead.",
                names.join(", ")
            )))
        }
    }
}

fn not_found(identifier: &str) -> Failure {
    Failure::new(format!(
        "No talia project matches '{identifier}'. Pass a project id or a path inside a project."
    ))
}

fn looks_like_id(identifier: &str) -> bool {
    regex::Regex::new(
        r"(?i)^(?:[a-z][a-z0-9-]*:)?[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$",
    )
    .is_ok_and(|pattern| pattern.is_match(identifier))
}

/// `None` for a path that does not exist, `Err` for one that cannot be read.
fn stat(path: &Path, identifier: &str) -> Result<Option<std::fs::Metadata>, Failure> {
    match std::fs::metadata(path) {
        Ok(found) => Ok(Some(found)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(_) => Err(not_found(identifier)),
    }
}

/// A project id, or a path inside a project's folder (the deepest project
/// wins). A path inside a git worktree resolves as the same path in the
/// repository's other checkouts. An explicitly tracked folder resolves to its
/// project when neither a root nor a linked checkout already matches.
async fn index(
    projects: &[Project],
    identifier: &str,
    cwd: &Path,
    home: Option<&Path>,
) -> Result<usize, Failure> {
    if let Some(at) = projects.iter().position(|project| project.id == identifier) {
        return Ok(at);
    }
    let requested = paths::resolve(cwd, &paths::expand_home(identifier, home));
    let resolved = paths::real_existing(&requested);
    // An unknown id would otherwise resolve as a path under the cwd's project.
    if resolved.is_none() && looks_like_id(identifier) {
        return Err(not_found(identifier));
    }
    let target = resolved.clone().unwrap_or_else(|| requested.clone());
    let roots: Vec<Root> = projects
        .iter()
        .enumerate()
        .map(|(index, project)| {
            let registered = PathBuf::from(&project.root);
            let real = paths::real_existing(&registered);
            Root {
                index,
                absent: real.is_none(),
                path: real.unwrap_or(registered),
            }
        })
        .collect();
    let containing_match = containing(&roots, projects, &target, Some(&requested))
        .first()
        .copied();
    if let (Some(_), Some(found)) = (&resolved, containing_match) {
        return Ok(found.index);
    }
    // Git needs an existing cwd, so a path that is not there yet resolves
    // through its nearest existing ancestor.
    let mut existing = target.clone();
    let mut info = stat(&existing, identifier)?;
    while info.is_none() {
        existing = match existing.parent() {
            Some(parent) => parent.to_owned(),
            None => return Err(not_found(identifier)),
        };
        info = stat(&existing, identifier)?;
    }
    let is_file = info.as_ref().is_some_and(std::fs::Metadata::is_file);
    let parent_of = |path: &Path| path.parent().unwrap_or(path).to_owned();
    let mut directory = if is_file {
        parent_of(&target)
    } else {
        target.clone()
    };
    let mut checkout_target = target.clone();
    if resolved.is_none() || existing != target {
        if existing != target && !info.is_some_and(|found| found.is_dir()) {
            return Err(not_found(identifier));
        }
        directory = paths::real(&existing);
        let rest = target.strip_prefix(&existing).unwrap_or(Path::new(""));
        checkout_target = paths::resolve(&directory, rest);
        if is_file {
            directory = parent_of(&directory);
        }
        let canonical = containing(&roots, projects, &checkout_target, Some(&requested))
            .first()
            .copied();
        if let Some(canonical) = canonical {
            // A registration whose own root is absent only matches by
            // spelling; keep it unless the canonical match is closer.
            let closer = containing_match.filter(|found| {
                found.absent
                    && depth(&found.path, &target) <= depth(&canonical.path, &checkout_target)
            });
            return Ok(closer.unwrap_or(canonical).index);
        }
    }
    if let Some(found) = containing_match.filter(|found| found.absent) {
        return Ok(found.index);
    }

    let listed: Vec<PathBuf> = checkouts(&directory)
        .await
        .iter()
        .map(|path| paths::real(path))
        .collect();
    let own = listed
        .iter()
        .filter(|checkout| contains(checkout, &checkout_target))
        .max_by_key(|checkout| length(checkout));
    let Some(own) = own else {
        return by_tracked_folder(projects, identifier, &checkout_target);
    };
    let rest = checkout_target.strip_prefix(own).unwrap_or(Path::new(""));
    let mut matches: Vec<usize> = Vec::new();
    for checkout in listed.iter().filter(|checkout| *checkout != own) {
        let there = paths::resolve(checkout, rest);
        let found = containing(&roots, projects, &there, None);
        let Some(deepest) = found.first().map(|root| length(&root.path)) else {
            continue;
        };
        for root in found
            .iter()
            .take_while(|root| length(&root.path) == deepest)
        {
            if !matches.contains(&root.index) {
                matches.push(root.index);
            }
        }
    }
    let shared = "is in a git worktree shared by several projects";
    match one_of(projects, identifier, &matches, shared)? {
        Some(found) => Ok(found),
        None => by_tracked_folder(projects, identifier, &checkout_target),
    }
}

pub(crate) async fn resolve(tools: &mut Tools<'_>, identifier: &str) -> Result<Project, Failure> {
    let mut projects = all(tools).await?;
    let around = tools.around;
    let found = index(&projects, identifier, &around.cwd, around.home.as_deref()).await?;
    if found < projects.len() {
        Ok(projects.swap_remove(found))
    } else {
        Err(not_found(identifier))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project(id: &str, root: &Path, tracked: &[&Path]) -> Project {
        Project {
            id: id.to_owned(),
            title: id.to_uppercase(),
            root: root.display().to_string(),
            tracked: tracked
                .iter()
                .map(|path| path.display().to_string())
                .collect(),
        }
    }

    async fn found(projects: &[Project], identifier: &str, cwd: &Path) -> Result<String, String> {
        index(projects, identifier, cwd, None)
            .await
            .map(|at| projects[at].id.clone())
            .map_err(|failure| failure.message)
    }

    #[tokio::test]
    async fn the_deepest_project_holds_a_path() {
        let home = tempfile::tempdir().unwrap();
        let outer = home.path().canonicalize().unwrap();
        let inner = outer.join("inner");
        let beside = outer.join("beside");
        std::fs::create_dir_all(inner.join("src")).unwrap();
        std::fs::create_dir_all(&beside).unwrap();
        let other = tempfile::tempdir().unwrap();
        let other = other.path().canonicalize().unwrap();
        let projects = [
            project("outer", &outer, &[&other]),
            project("inner", &inner, &[]),
        ];
        assert_eq!(found(&projects, ".", &inner).await.unwrap(), "inner");
        assert_eq!(
            found(&projects, "src/new.rs", &inner).await.unwrap(),
            "inner"
        );
        assert_eq!(found(&projects, "beside", &outer).await.unwrap(), "outer");
        assert_eq!(found(&projects, "inner", &outer).await.unwrap(), "inner");
        assert_eq!(found(&projects, ".", &other).await.unwrap(), "outer");
        assert_eq!(found(&projects, "outer", &other).await.unwrap(), "outer");
        let missing = "00000000-0000-4000-8000-000000000000";
        assert!(found(&projects, missing, &inner).await.is_err());
    }
}
