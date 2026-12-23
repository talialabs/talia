//! The repositories a new worktree takes in a project of several (`threadRepositories.ts`,
//! `WorktreeRepositoriesControl.tsx`).

use serde_json::{Value, json};

use crate::threads::Workspace;

/// Up to as many as this, a new worktree takes them all unless the user says otherwise
/// (`TASK_FOLDER_DEFAULT_REPOSITORIES_MAX`). A list longer than this gets a filter, too.
pub const DEFAULT_MAX: usize = 8;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Choice {
    pub path: String,
    pub name: String,
    /// Where it is in the project folder; none for the folder itself and for one outside it.
    pub inside: Option<String>,
}

/// What the server says of the folders of a project.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Folders {
    /// Those a worktree can be made of.
    pub choices: Vec<Choice>,
    /// One of them is a repository, so a new worktree can be asked for where the project folder
    /// itself is none.
    pub git: bool,
}

/// The payload of `workspace.listFolders`.
#[must_use]
pub fn list(project: &str) -> Value {
    json!({"projectId": project})
}

/// `answer` is that of `workspace.listFolders`; `root` is the project's folder.
#[must_use]
pub fn read(answer: &Value, root: &str) -> Folders {
    let folders = answer["folders"].as_array().map(Vec::as_slice);
    let mut read = Folders::default();
    for folder in folders.unwrap_or_default() {
        if folder["state"] != "git" {
            continue;
        }
        read.git = true;
        // One without a commit has nothing to check out.
        if folder["hasCommits"] == false {
            continue;
        }
        let path = folder["path"].as_str().unwrap_or_default();
        read.choices.push(Choice {
            path: path.to_owned(),
            name: folder["name"].as_str().unwrap_or_default().to_owned(),
            inside: inside(root, path),
        });
    }
    read
}

/// `path` from `root`, when it is below it.
pub(crate) fn inside(root: &str, path: &str) -> Option<String> {
    fn parts(path: &str) -> impl Iterator<Item = &str> {
        path.split(['/', '\\']).filter(|part| !part.is_empty())
    }
    let posix = root.starts_with('/');
    let mut rest = parts(path);
    for part in parts(root) {
        let same = rest.next()?;
        let same = if posix {
            same == part
        } else {
            same.to_lowercase() == part.to_lowercase()
        };
        if !same {
            return None;
        }
    }
    let rest: Vec<&str> = rest.collect();
    (!rest.is_empty()).then(|| rest.join("/"))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Selection {
    /// The chosen paths, in the order of the choices.
    pub selected: Vec<String>,
    /// What the control says.
    pub label: String,
    /// Nothing is selected only because there are too many to take them all by default.
    pub needs_choice: bool,
    /// What the launch says; none until the user chooses, so the server does what it does.
    pub send: Option<Vec<String>>,
}

/// `choices` is none while the server is asked, `chosen` none while the user has said nothing
/// (`resolveWorktreeRepositorySelection`).
#[must_use]
pub fn selection(choices: Option<&[Choice]>, chosen: Option<&[String]>) -> Selection {
    let Some(choices) = choices else {
        return Selection {
            selected: chosen.unwrap_or_default().to_vec(),
            label: "Repositories".to_owned(),
            needs_choice: false,
            send: chosen.map(<[String]>::to_vec),
        };
    };
    let all = choices.len() <= DEFAULT_MAX;
    let selected: Vec<String> = { choices.iter() }
        .filter(|choice| chosen.map_or(all, |chosen| chosen.contains(&choice.path)))
        .map(|choice| choice.path.clone())
        .collect();
    let needs_choice = chosen.is_none() && !all;
    let count = selected.len();
    let label = if needs_choice {
        "Choose repositories".to_owned()
    } else if count == 0 {
        "No repositories".to_owned()
    } else if count == 1 {
        "1 repository".to_owned()
    } else if count == choices.len() {
        "All repositories".to_owned()
    } else {
        format!("{count} repositories")
    };
    Selection {
        send: chosen.map(|_| selected.clone()),
        selected,
        label,
        needs_choice,
    }
}

/// The folder a launch works in, for a project of several: `workspace` is what the branch alone
/// says, `plain` that the project folder is no repository, and `base` what was typed for one.
#[must_use]
pub fn workspace(
    workspace: Option<Workspace>,
    plain: bool,
    base: &str,
    from_origin: bool,
    repositories: Option<Vec<String>>,
) -> Option<Workspace> {
    if plain {
        let base = base.trim();
        return Some(Workspace::Tracked {
            base: None,
            plain_base: (!base.is_empty()).then(|| base.to_owned()),
            from_origin,
            repositories,
        });
    }
    match workspace {
        Some(Workspace::Worktree { base, from_origin }) if repositories.is_some() => {
            Some(Workspace::Tracked {
                base: Some(base),
                plain_base: None,
                from_origin,
                repositories,
            })
        }
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_choices_and_their_words_are_the_web_apps() {
        let expected: Value = serde_json::from_str(include_str!(
            "../../tests/upstream/expected/repositories.json"
        ))
        .unwrap();
        for case in expected["folders"].as_array().unwrap() {
            let root = case["root"].as_str().unwrap();
            let folders = read(&json!({"folders": case["folders"]}), root);
            let choices: Vec<Value> = { folders.choices.iter() }
                .map(|one| {
                    let mut value = json!({"repositoryPath": one.path, "name": one.name});
                    if let Some(inside) = &one.inside {
                        value["relativePath"] = inside.as_str().into();
                    }
                    value
                })
                .collect();
            assert_eq!(json!(choices), case["choices"], "{root}");
        }
        let cases = expected["selections"].as_array().unwrap();
        assert!(cases.len() > 10);
        for case in cases {
            let choices: Option<Vec<Choice>> = case["count"].as_u64().map(|count| {
                (0..count)
                    .map(|at| Choice {
                        path: format!("/r/{at}"),
                        name: format!("{at}"),
                        inside: None,
                    })
                    .collect()
            });
            let chosen: Option<Vec<String>> = case["chosen"].as_array().map(|chosen| {
                { chosen.iter() }
                    .map(|path| path.as_str().unwrap().to_owned())
                    .collect()
            });
            let ours = selection(choices.as_deref(), chosen.as_deref());
            let said = &case["answer"];
            assert_eq!(json!(ours.selected), said["selected"], "{case}");
            assert_eq!(ours.label, said["label"], "{case}");
            assert_eq!(ours.needs_choice, said["needsChoice"], "{case}");
            let sent = ours.send.map(|paths| {
                { paths.iter() }
                    .map(|path| json!({"path": path}))
                    .collect::<Vec<_>>()
            });
            assert_eq!(json!(sent), said["strategyRepositories"], "{case}");
        }
    }

    #[test]
    fn a_plain_folder_sends_no_branch_of_its_own() {
        let said = workspace(None, true, " main ", false, Some(vec!["/r/a".to_owned()]));
        assert_eq!(
            said.unwrap().wire(),
            json!({
                "type": "worktree", "plainProjectBaseRef": "main",
                "repositories": [{"path": "/r/a"}],
            })
        );
        let repo = Some(Workspace::Worktree {
            base: "main".to_owned(),
            from_origin: true,
        });
        let kept = workspace(repo.clone(), false, "", true, None);
        assert_eq!(kept, repo);
        assert_eq!(
            workspace(repo, false, "", true, Some(Vec::new()))
                .unwrap()
                .wire(),
            json!({
                "type": "worktree", "baseRef": "main",
                "repositories": [], "startFromOrigin": true,
            })
        );
    }
}
