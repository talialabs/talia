//! `talia project add, remove, rename` (`cli/project.ts`): through the running
//! server's HTTP API, or on the data itself when no server runs.
//!
//! **What deletes**: `remove` sends `project.delete`; with `--force` the
//! server (or, without one, its features in this process) deletes the
//! project's threads before the project. Nothing is deleted here.

use std::path::{Path, PathBuf};

use axum::http::{Method, header};
use serde_json::{Value, json};
use talia_auth::standard_client_scopes;
use talia_contracts::ProjectTrackedFolder;
use unicode_segmentation::UnicodeSegmentation as _;

use crate::Around;
use crate::change::{self, Change};
use crate::failure::Failure;
use crate::http::Answer;
use crate::paths;
use crate::server;
use crate::spec::Line;

/// `PROJECT_TRACKED_FOLDERS_MAX`.
const MAX_TRACKED: usize = 128;
const NAME_UNITS: usize = 128;

struct Project {
    id: String,
    title: String,
    root: String,
    archived: bool,
    /// Those added by hand: path and name.
    added: Vec<(String, String)>,
}

/// What a command asks for, checked before anything is opened.
enum Request {
    Add {
        path: String,
        title: Option<String>,
        track: Vec<String>,
    },
    Remove {
        project: String,
        force: bool,
    },
    Rename {
        project: String,
        title: String,
    },
}

fn text<'a>(value: &'a Value, name: &str) -> &'a str {
    value.get(name).and_then(Value::as_str).unwrap_or_default()
}

fn request(line: &Line) -> Result<Request, Failure> {
    Ok(match line.path.get(1).copied() {
        Some("add") => {
            let path = line.argument(0).to_owned();
            // Resolving "" gives the current folder, which the user did not name.
            if talia_prims::js::trim(&path).is_empty() {
                return Err(Failure::new("Project path cannot be empty."));
            }
            let track: Vec<String> = line.all("track").map(str::to_owned).collect();
            if track
                .iter()
                .any(|folder| talia_prims::js::trim(folder).is_empty())
            {
                return Err(Failure::new("--track folder path cannot be empty."));
            }
            Request::Add {
                path,
                title: line.get("title").map(str::to_owned),
                track,
            }
        }
        Some("remove") => Request::Remove {
            project: line.argument(0).to_owned(),
            force: line.switch("force"),
        },
        Some("rename") => Request::Rename {
            project: line.argument(0).to_owned(),
            title: line.argument(1).to_owned(),
        },
        _ => return Err(Failure::new("This command is not available yet.")),
    })
}

/// `resolveProjectTitle`.
fn title_for(root: &Path, explicit: Option<&str>) -> Result<String, Failure> {
    if let Some(explicit) = explicit {
        let trimmed = talia_prims::js::trim(explicit);
        if trimmed.is_empty() {
            return Err(Failure::new("Project title cannot be empty."));
        }
        return Ok(trimmed.to_owned());
    }
    let name = root
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let name = talia_prims::js::trim(&name);
    Ok(if name.is_empty() { "project" } else { name }.to_owned())
}

/// Where the folder a user typed is, whether or not it is there.
fn absolute(around: &Around, value: &str) -> PathBuf {
    let expanded = paths::expand_home(value, around.home.as_deref());
    paths::resolve(&around.cwd, &expanded)
}

/// The folder a typed path names: leading spaces in front of an absolute one are
/// a slip of the shell.
fn typed(around: &Around, input: &str) -> PathBuf {
    let mut input = input;
    let rooted = paths::expand_home(talia_prims::js::trim(input), around.home.as_deref());
    if input != input.trim_start() && rooted.has_root() {
        input = input.trim_start();
    }
    absolute(around, input)
}

/// `normalizeWorkspaceRoot` of a folder that must be there.
fn workspace_root(around: &Around, input: &str) -> Result<PathBuf, Failure> {
    let root = typed(around, input);
    let shown = root.display();
    match std::fs::metadata(&root) {
        Ok(found) if found.is_dir() => Ok(root),
        Ok(_) => Err(Failure::new(format!(
            "Workspace root is not a directory: {shown}"
        ))),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Err(Failure::new(format!(
            "Workspace root does not exist: {shown}"
        ))),
        Err(_) => Err(Failure::new(format!(
            "Failed to stat workspace root '{shown}' during 'validate-existing'."
        ))),
    }
}

/// A stored root without the separators at its end.
fn bare(root: &str) -> &str {
    let trimmed = root.trim_end_matches('/');
    if trimmed.is_empty() { "/" } else { trimmed }
}

fn by_root<'a>(projects: &'a [Project], root: &str) -> Option<&'a Project> {
    projects
        .iter()
        .find(|project| project.root == root)
        .or_else(|| {
            projects
                .iter()
                .find(|project| bare(&project.root) == bare(root))
        })
}

/// The project a user names by its id or its folder, also a folder that is
/// gone.
fn target<'a>(
    around: &Around,
    projects: &'a [Project],
    identifier: &str,
) -> Result<&'a Project, Failure> {
    let trimmed = talia_prims::js::trim(identifier);
    if trimmed.is_empty() {
        return Err(Failure::new("Project identifier cannot be empty."));
    }
    if let Some(found) = projects.iter().find(|project| project.id == trimmed) {
        return Ok(found);
    }
    let root = typed(around, identifier);
    if let Some(found) = by_root(projects, &root.display().to_string()) {
        return Ok(found);
    }
    // A stored root keeps the path the project was added with, which may pass
    // through a link.
    let real = paths::real(&root);
    let matches: Vec<&Project> = projects
        .iter()
        .filter(|project| paths::real(Path::new(&project.root)) == real)
        .collect();
    match matches.as_slice() {
        [one] => Ok(one),
        [] => Err(Failure::new(format!(
            "No active project found for '{identifier}'."
        ))),
        several => {
            let roots: Vec<&str> = several
                .iter()
                .map(|project| project.root.as_str())
                .collect();
            Err(Failure::new(format!(
                "'{identifier}' matches several projects ({}). Use a project id or one of those paths.",
                roots.join(", ")
            )))
        }
    }
}

/// `cutGraphemes`: at most `limit` UTF-16 units, without cutting a letter from
/// its marks.
fn cut(value: &str, limit: usize) -> String {
    let units = |text: &str| text.encode_utf16().count();
    if units(value) <= limit {
        return value.to_owned();
    }
    let mark = regex::Regex::new(r"^\p{M}").ok();
    let mut kept = 0;
    let mut length = 0;
    for (at, segment) in value.grapheme_indices(true) {
        length += units(segment);
        if length > limit {
            break;
        }
        let end = at + segment.len();
        let marked = mark
            .as_ref()
            .zip(value.get(end..))
            .is_some_and(|(mark, rest)| mark.is_match(rest));
        if !marked {
            kept = end;
        }
    }
    value.get(..kept).unwrap_or_default().to_owned()
}

/// The folders named with `--track`, each once.
fn named(around: &Around, track: &[String]) -> Vec<(String, String)> {
    let mut named: Vec<(String, String)> = Vec::new();
    for folder in track {
        let path = absolute(around, folder);
        let name = path.file_name().map_or_else(
            || path.display().to_string(),
            |name| name.to_string_lossy().into_owned(),
        );
        let name = talia_prims::js::trim(&name);
        let name = if name.is_empty() { "folder" } else { name };
        let name = talia_prims::js::trim(&cut(name, NAME_UNITS)).to_owned();
        let path = path.display().to_string();
        if !named.iter().any(|(known, _)| *known == path) {
            named.push((path, name));
        }
    }
    named
}

fn folders(pairs: &[(String, String)]) -> Value {
    pairs
        .iter()
        .map(|(path, name)| json!({ "path": path, "name": name }))
        .collect()
}

fn too_many(count: usize) -> Failure {
    Failure::new(format!(
        "--track names {count} folders, but a project tracks at most {MAX_TRACKED}."
    ))
}

/// What the server answered to a request it did not accept.
fn refused(answer: &Answer) -> Failure {
    // Without a server, what it would have logged is the only account there is.
    if let Some(reason) = &answer.reason {
        return Failure::new(reason.clone());
    }
    let status = answer.status;
    let body: Value = serde_json::from_slice(&answer.body).unwrap_or_default();
    let (code, trace) = (text(&body, "code"), text(&body, "traceId"));
    if code.is_empty() {
        return Failure::new(format!(
            "Server request failed with undeclared status {}.",
            status.as_u16()
        ));
    }
    Failure::new(format!("Server request failed ({code}, trace {trace})."))
}

/// The server, or the data itself, with a session for this command.
struct Api<'a> {
    around: &'a Around,
    change: Change,
    token: String,
}

impl Api<'_> {
    async fn call(
        &mut self,
        method: Method,
        path: &str,
        body: Option<&Value>,
    ) -> Result<Answer, Failure> {
        let authorization = format!("Bearer {}", self.token);
        let mut headers = vec![(header::AUTHORIZATION.as_str(), authorization.as_str())];
        let body = body
            .map(talia_json::to_vec)
            .transpose()
            .map_err(|error| Failure::new(error.to_string()))?;
        if body.is_some() {
            headers.push((header::CONTENT_TYPE.as_str(), "application/json"));
        }
        let answer = self
            .change
            .request(self.around, method, path, &headers, body)
            .await?;
        Ok(answer)
    }

    /// The projects that were not deleted.
    async fn projects(&mut self) -> Result<Vec<Project>, Failure> {
        let answer = self.call(Method::GET, "/api/projects", None).await?;
        if !answer.status.is_success() {
            return Err(refused(&answer));
        }
        let body = answer.body;
        let snapshot: Value = serde_json::from_slice(&body)
            .map_err(|error| Failure::new(format!("The server's answer: {error}")))?;
        let listed = snapshot.get("projects").and_then(Value::as_array);
        Ok(listed
            .into_iter()
            .flatten()
            .filter(|project| project.get("deletedAt").is_none_or(Value::is_null))
            .map(|project| Project {
                id: text(project, "id").to_owned(),
                title: text(project, "title").to_owned(),
                root: text(project, "workspaceRoot").to_owned(),
                archived: project.get("archivedAt").is_some_and(|at| !at.is_null()),
                added: project
                    .get("trackedFolders")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter(|folder| {
                        folder.get("discovered").and_then(Value::as_bool) != Some(true)
                    })
                    .map(|folder| {
                        (
                            text(folder, "path").to_owned(),
                            text(folder, "name").to_owned(),
                        )
                    })
                    .collect(),
            })
            .collect())
    }

    async fn mutate(&mut self, mutation: &Value) -> Result<Answer, Failure> {
        self.call(Method::POST, "/api/projects/mutate", Some(mutation))
            .await
    }

    /// Makes a change; a refusal becomes the command's failure.
    async fn dispatch(&mut self, mutation: &Value) -> Result<(), Failure> {
        let answer = self.mutate(mutation).await?;
        if answer.status.is_success() {
            Ok(())
        } else {
            Err(refused(&answer))
        }
    }
}

/// Every folder the project works in besides `root`: those inside it that have
/// their own history, then those named. This command runs on the machine of
/// the folders, so it looks itself.
async fn tracked_folders(root: &str, named: &[(String, String)]) -> Result<Vec<Value>, Failure> {
    let stored: Vec<ProjectTrackedFolder> = named
        .iter()
        .filter_map(|(path, name)| {
            Some(ProjectTrackedFolder {
                path: path.as_str().try_into().ok()?,
                name: name.as_str().try_into().ok()?,
                discovered: None,
            })
        })
        .collect();
    talia_vcs::project_folders(root, stored)
        .await
        .iter()
        .map(serde_json::to_value)
        .collect::<Result<_, _>>()
        .map_err(|error| Failure::new(error.to_string()))
}

async fn add(
    api: &mut Api<'_>,
    path: &str,
    title: Option<&str>,
    track: &[String],
) -> Result<String, Failure> {
    let around = api.around;
    let projects = api.projects().await?;
    let root_path = workspace_root(around, path)?;
    let root = root_path.display().to_string();
    // Stored roots are trimmed, so saving this one could register its sibling.
    if root != root.trim_end() {
        return Err(Failure::new(
            "Project paths cannot end in whitespace. Rename the folder before adding it.",
        ));
    }
    let named = named(around, track);
    // Adding the folder of an archived project brings it back, as the clients do.
    let existing = by_root(&projects, &root);
    if let Some(project) = existing.filter(|project| project.archived) {
        let title = title.map(|title| title_for(&root_path, Some(title)));
        let title = title.transpose()?;
        let added: Vec<_> = named
            .into_iter()
            .filter(|(path, _)| !project.added.iter().any(|(known, _)| known == path))
            .collect();
        // An update replaces the whole list of added folders.
        let mut all = project.added.clone();
        all.extend(added.iter().cloned());
        if all.len() > MAX_TRACKED {
            return Err(too_many(all.len()));
        }
        let mut update = json!({
            "type": "project.update",
            "commandId": around.env.uuids.v4(),
            "projectId": project.id,
            "archived": false,
        });
        if let Some(update) = update.as_object_mut() {
            if let Some(title) = &title {
                update.insert("title".to_owned(), title.as_str().into());
            }
            if !added.is_empty() {
                update.insert("trackedFolders".to_owned(), folders(&all));
            }
        }
        api.dispatch(&update).await?;
        let said = format!(
            "Unarchived project {} ({}) at {root}.",
            project.id,
            title.as_deref().unwrap_or(&project.title)
        );
        return Ok(match added.len() {
            0 => said,
            1 => format!("{said} It now also covers 1 more folder."),
            count => format!("{said} It now also covers {count} more folders."),
        });
    }
    if existing.is_some() {
        return Err(Failure::new(format!(
            "An active project already exists for '{root}'."
        )));
    }
    let title = title_for(&root_path, title)?;
    if named.len() > MAX_TRACKED {
        return Err(too_many(named.len()));
    }
    let tracked = tracked_folders(&root, &named).await?;
    let id = around.env.uuids.v4();
    let mut create = json!({
        "type": "project.create",
        "commandId": around.env.uuids.v4(),
        "projectId": id,
        "title": title,
        "workspaceRoot": root,
    });
    let count = tracked.len();
    if let (Some(create), false) = (create.as_object_mut(), tracked.is_empty()) {
        create.insert("trackedFolders".to_owned(), Value::Array(tracked));
    }
    api.dispatch(&create).await?;
    let said = format!("Added project {id} ({title}) at {root}.");
    Ok(match count {
        0 => said,
        1 => format!("{said} It also covers 1 other folder."),
        count => format!("{said} It also covers {count} other folders."),
    })
}

async fn apply(api: &mut Api<'_>, request: &Request) -> Result<String, Failure> {
    let around = api.around;
    match request {
        Request::Add { path, title, track } => add(api, path, title.as_deref(), track).await,
        Request::Remove { project, force } => {
            let projects = api.projects().await?;
            let project = target(around, &projects, project)?;
            let delete = json!({
                "type": "project.delete",
                "commandId": around.env.uuids.v4(),
                "projectId": project.id,
                "force": force,
            });
            let answer = api.mutate(&delete).await?;
            if !answer.status.is_success() {
                let body_of: Value = serde_json::from_slice(&answer.body).unwrap_or_default();
                return Err(if text(&body_of, "reason") == "project_not_empty" {
                    Failure::new(format!(
                        "Project {} ({}) is not empty. Pass --force to remove it and its threads.",
                        project.id, project.title
                    ))
                } else {
                    refused(&answer)
                });
            }
            Ok(format!(
                "Removed project {} ({}).",
                project.id, project.title
            ))
        }
        Request::Rename { project, title } => {
            let projects = api.projects().await?;
            let project = target(around, &projects, project)?;
            let next = title_for(Path::new(&project.root), Some(title))?;
            if next == project.title {
                return Ok(format!("Project {} is already named {next}.", project.id));
            }
            api.dispatch(&json!({
                "type": "project.update",
                "commandId": around.env.uuids.v4(),
                "projectId": project.id,
                "title": next,
            }))
            .await?;
            Ok(format!("Renamed project {} to {next}.", project.id))
        }
    }
}

pub(crate) async fn run(line: &Line, around: &Around) -> Result<(), Failure> {
    let request = request(line)?;
    let base_dir = server::data_dir(around, line.get("base-dir"))?;
    let scopes = standard_client_scopes();
    let request = &request;
    let said = change::change(
        around,
        &base_dir,
        "talia cli",
        &scopes,
        |change, token| async move {
            let mut api = Api {
                around,
                change,
                token,
            };
            apply(&mut api, request).await
        },
    )
    .await?;
    crate::print(&said);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_name_is_cut_without_splitting_a_letter() {
        assert_eq!(cut("abc", 3), "abc");
        assert_eq!(cut("abcd", 3), "abc");
        assert_eq!(cut("ab😀d", 3), "ab");
    }
}
