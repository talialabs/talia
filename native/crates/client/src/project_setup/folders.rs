//! The folders a project works in besides its own, and the commands its `t3.json` sets up
//! worktrees with: the requests, and what their answers mean
//! (`ProjectRepositoriesSettings.tsx`, `ProjectWorktreeLayoutSettings.tsx`).

use std::collections::HashSet;

use serde_json::{Value, json};

use crate::Call;

/// How many folders a project can have (`PROJECT_TRACKED_FOLDERS_MAX`).
pub const MAX_FOLDERS: usize = 128;
/// The longest name a folder can have, in UTF-16 units.
const LONGEST_NAME: usize = 128;

/// What is on disk at a folder's path.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Git,
    Plain,
    Missing,
}

impl State {
    #[must_use]
    pub fn words(self) -> &'static str {
        match self {
            Self::Git => "Git repository",
            Self::Plain => "Folder",
            Self::Missing => "Missing",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tracked {
    pub path: String,
    pub name: String,
    /// The server found it inside the project's folder, so it cannot be taken away.
    pub discovered: bool,
    pub state: Option<State>,
}

#[must_use]
pub fn list(project: &str) -> Call {
    Call::read("workspace.listFolders", json!({ "projectId": project }))
}

/// The folders in the answer to [`list`].
#[must_use]
pub fn listed(answer: &Value) -> Vec<Tracked> {
    let folders = answer["folders"].as_array().into_iter().flatten();
    folders
        .filter_map(|one| {
            Some(Tracked {
                path: one["path"].as_str()?.to_owned(),
                name: one["name"].as_str()?.to_owned(),
                discovered: one["discovered"] == true,
                state: match one["state"].as_str() {
                    Some("git") => Some(State::Git),
                    Some("plain") => Some(State::Plain),
                    Some("missing") => Some(State::Missing),
                    _ => None,
                },
            })
        })
        .collect()
}

/// Looks for the folders the files of the project's folder name.
#[must_use]
pub fn scan(root: &str) -> Call {
    Call::read("workspace.scanFolders", json!({ "workspaceRoot": root }))
}

/// A folder that can be added.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Added {
    pub path: String,
    pub name: String,
}

/// What a `.code-workspace` file lists that the project does not have yet
/// (`suggestedTrackedFolders`): from the answer to [`scan`].
#[must_use]
pub fn suggested(tracked: &[Tracked], answer: &Value) -> Vec<Added> {
    let mut seen: HashSet<&str> = tracked.iter().map(|one| one.path.as_str()).collect();
    let folders = answer["folders"].as_array().into_iter().flatten();
    folders
        .filter_map(|one| {
            let path = one["path"].as_str()?;
            if one["source"] != "code-workspace" || !seen.insert(path) {
                return None;
            }
            let name = cut(one["name"].as_str().unwrap_or_default());
            Some(Added {
                path: path.to_owned(),
                name: if name.is_empty() { path } else { name }.to_owned(),
            })
        })
        .collect()
}

/// A name as long as the server takes it.
fn cut(name: &str) -> &str {
    let mut units = 0;
    let end = name.char_indices().find(|(_, one)| {
        units += one.len_utf16();
        units > LONGEST_NAME
    });
    name[..end.map_or(name.len(), |(at, _)| at)].trim()
}

/// Relative to the project's folder when inside it (`trackedFolderDisplayPath`).
#[must_use]
pub fn shown_path<'a>(path: &'a str, root: &str) -> &'a str {
    let root = root.trim_end_matches('/');
    let inside = path
        .strip_prefix(root)
        .and_then(|rest| rest.strip_prefix('/'))
        .filter(|rest| !rest.is_empty());
    inside.unwrap_or(path)
}

/// What the written path adds (`resolveTrackedFolderInput`). `listed` is the folder the server
/// listed for it and `exact` the folder of that list that is written whole; both resolve `~/`.
/// Without them only an absolute path is safe to send.
#[must_use]
pub fn addable(query: &str, listed: Option<&str>, exact: Option<&str>) -> Option<Added> {
    let query = query.trim();
    if query.is_empty() {
        return None;
    }
    let raw = exact.or_else(|| {
        if query.ends_with('/') && listed.is_some() {
            listed
        } else {
            query.starts_with('/').then_some(query)
        }
    })?;
    let trimmed = raw.trim_end_matches('/');
    let path = if trimmed.is_empty() { raw } else { trimmed };
    let base = path.rsplit('/').find(|part| !part.is_empty())?;
    let name = cut(base.trim_start());
    (!name.is_empty()).then(|| Added {
        path: path.to_owned(),
        name: name.to_owned(),
    })
}

/// Adds one folder. The server applies it to its own list, which another app may have changed
/// since this one was read.
#[must_use]
pub fn track(command: &str, project: &str, folder: &Added) -> Call {
    let payload = json!({
        "type": "project.update", "commandId": command, "projectId": project,
        "trackFolders": [{"path": folder.path, "name": folder.name}],
    });
    Call::change("projects.mutate", payload)
}

/// Takes one folder out of the project; nothing on disk changes.
#[must_use]
pub fn untrack(command: &str, project: &str, path: &str) -> Call {
    let payload = json!({
        "type": "project.update", "commandId": command, "projectId": project,
        "untrackFolders": [path],
    });
    Call::change("projects.mutate", payload)
}

/// One of the commands a project's `t3.json` declares, as it reads now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Declared {
    /// `create` or `remove`.
    pub kind: String,
    pub command: String,
    /// A person approved this exact text for this project.
    pub approved: bool,
}

impl Declared {
    #[must_use]
    pub fn title(&self) -> &'static str {
        if self.kind == "remove" {
            "Remove command"
        } else {
            "Create command"
        }
    }

    #[must_use]
    pub fn about(&self) -> &'static str {
        if self.kind == "remove" {
            "Runs when a thread's worktree is removed"
        } else {
            "Runs when a worktree thread starts, and when its folder is restored"
        }
    }
}

#[must_use]
pub fn layout(project: &str) -> Call {
    Call::read("workspace.layoutCommands", json!({ "projectId": project }))
}

/// The commands in the answer to [`layout`] and [`approve`].
#[must_use]
pub fn declared(answer: &Value) -> Vec<Declared> {
    let commands = answer["commands"].as_array().into_iter().flatten();
    commands
        .filter_map(|one| {
            Some(Declared {
                kind: one["kind"].as_str()?.to_owned(),
                command: one["command"].as_str()?.to_owned(),
                approved: one["approved"] == true,
            })
        })
        .collect()
}

/// Approves the command as it was read, or, with no text, takes the approval back. A file that
/// changed since is so not approved unseen.
#[must_use]
pub fn approve(project: &str, kind: &str, command: Option<&str>) -> Call {
    let payload = json!({
        "projectId": project, "approvals": [{"kind": kind, "command": command}],
    });
    Call::change("workspace.approveLayoutCommands", payload)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tracked(path: &str) -> Tracked {
        Tracked {
            path: path.to_owned(),
            name: "one".to_owned(),
            discovered: false,
            state: None,
        }
    }

    #[test]
    fn a_workspace_files_folders_are_offered_once_and_only_the_new_ones() {
        let found = json!({"folders": [
            {"path": "/a", "name": "a", "source": "code-workspace"},
            {"path": "/b", "name": "b", "source": "code-workspace"},
            {"path": "/b", "name": "again", "source": "code-workspace"},
            {"path": "/c", "name": "c", "source": "repository"},
        ]});
        let offered = suggested(&[tracked("/a")], &found);
        let names: Vec<&str> = offered.iter().map(|one| one.name.as_str()).collect();
        assert_eq!(names, ["b"]);
    }

    #[test]
    fn a_path_inside_the_project_is_shown_from_it() {
        assert_eq!(shown_path("/srv/app/web", "/srv/app/"), "web");
        assert_eq!(shown_path("/srv/app", "/srv/app"), "/srv/app");
        assert_eq!(shown_path("/srv/apples", "/srv/app"), "/srv/apples");
    }

    #[test]
    fn a_written_path_adds_a_folder_only_when_it_names_one() {
        let added = |query, listed, exact| addable(query, listed, exact).map(|one| one.path);
        assert_eq!(added("", None, None), None);
        assert_eq!(added("~/co", Some("/home/u/"), None), None);
        assert_eq!(added("/srv/lib/", None, None).as_deref(), Some("/srv/lib"));
        assert_eq!(
            added("~/code/", Some("/home/u/code"), None).as_deref(),
            Some("/home/u/code")
        );
        assert_eq!(
            added("~/code/li", Some("/home/u/code"), Some("/home/u/code/li")).as_deref(),
            Some("/home/u/code/li")
        );
        assert_eq!(added("/", None, None), None);
    }
}
