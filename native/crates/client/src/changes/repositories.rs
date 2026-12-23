//! The changes panel of a project with several repositories (`DiffPanel.tsx` and
//! `threadRepositories.ts`): which repositories its Git scopes can read, and the patches a
//! turn's diff is made of.

use std::collections::{HashMap, HashSet};

use serde_json::Value;

use crate::details_card::repositories::{self as listed, Folder, Origin, Repository, TaskFolder};
use crate::rewind::{Mark, Scope};

use super::TRUNCATED;

/// Every repository a thread can read Git changes of: the ones it changed first, then the rest of
/// its task folder's worktrees, or of the project's tracked repositories when it runs in place
/// (`threadGitRepositories`). `folders` are the project's, for a thread in the project folder
/// itself.
#[must_use]
pub fn reached(
    scopes: &[Scope],
    marks: &[Mark],
    task: Option<&TaskFolder>,
    folders: Option<&[Folder]>,
    thread_cwd: Option<&str>,
) -> Vec<Repository> {
    let changed = listed::changed(scopes, marks, None);
    let one = |path: &str, name: &str, cwd: &str, origin| Repository {
        path: path.to_owned(),
        name: name.to_owned(),
        cwd: cwd.to_owned(),
        origin,
    };
    let reached: Vec<Repository> = match task {
        Some(task) => { task.repositories.iter() }
            .map(|r| {
                one(
                    &r.repository_path,
                    &r.name,
                    &r.worktree_path,
                    Origin::Worktree,
                )
            })
            .collect(),
        None => { folders.unwrap_or_default().iter() }
            .filter(|folder| folder.git && thread_cwd != Some(folder.path.as_str()))
            .map(|folder| one(&folder.path, &folder.name, &folder.path, Origin::Changed))
            .collect(),
    };
    if reached.is_empty() {
        return changed;
    }
    // A checkpoint scope keeps the folder it was captured in, which a moved thread has left.
    let by_path: HashMap<&str, &Repository> = { reached.iter() }
        .map(|one| (one.path.as_str(), one))
        .collect();
    let named: HashSet<&str> = changed.iter().map(|one| one.path.as_str()).collect();
    let first = changed
        .iter()
        .map(|one| *by_path.get(one.path.as_str()).unwrap_or(&one));
    let rest = { reached.iter() }.filter(|one| !named.contains(one.path.as_str()));
    first.chain(rest).cloned().collect()
}

/// One patch of a turn's diff (`TurnDiffSection`). The paths in it are from `relative_path`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Section {
    pub key: String,
    pub name: String,
    /// None for the thread's own folder.
    pub repository: Option<String>,
    /// Empty for the thread's own folder.
    pub relative_path: String,
    pub patch: String,
    /// The server has cut it off.
    pub cut: bool,
}

/// The patches of an answer to `orchestration.getTurnDiff`, the thread folder's own first
/// (`turnDiffSections`). `root` is that folder's name. Empty patches are left out.
#[must_use]
pub fn sections(answer: &Value, root: &str) -> Vec<Section> {
    let section = |key: &str, name: &str, repository: Option<&str>, inside: &str, patch: &Value| {
        let patch = patch.as_str().filter(|patch| !patch.trim().is_empty())?;
        let cut = patch.ends_with(TRUNCATED);
        Some(Section {
            key: key.to_owned(),
            name: name.to_owned(),
            repository: repository.map(str::to_owned),
            relative_path: inside.to_owned(),
            patch: patch.strip_suffix(TRUNCATED).unwrap_or(patch).to_owned(),
            cut,
        })
    };
    let own = section(".", root, None, "", &answer["diff"]);
    let repositories = answer["repositories"].as_array().map(Vec::as_slice);
    let others = { repositories.unwrap_or_default().iter() }.filter_map(|one| {
        let text = |key: &str| one[key].as_str().unwrap_or_default();
        let path = text("repositoryPath");
        let inside = text("relativePath");
        section(path, text("name"), Some(path), inside, &one["diff"])
    });
    own.into_iter().chain(others).collect()
}

#[cfg(test)]
mod tests {
    use serde::Deserialize;
    use serde_json::json;

    use super::*;

    fn expected() -> Value {
        serde_json::from_str(include_str!(
            "../../tests/upstream/expected/diff-repositories.json"
        ))
        .expect("json")
    }

    fn cases<'a>(all: &'a Value, part: &str) -> &'a [Value] {
        all[part].as_array().expect("cases")
    }

    #[test]
    fn the_panel_reaches_the_repositories_upstream_does() {
        let all = expected();
        assert!(cases(&all, "reached").len() > 5);
        for case in cases(&all, "reached") {
            let scopes = Vec::<Scope>::deserialize(&case["scopes"]).expect("scopes");
            let marks: Vec<Mark> = { case["marks"].as_array().expect("marks").iter() }
                .map(|mark| Mark {
                    scope: mark["scopeId"].as_str().expect("a scope").to_owned(),
                    run: mark["runId"].as_str().map(str::to_owned),
                    ordinal_in_scope: mark["ordinalWithinScope"]
                        .as_u64()
                        .and_then(|ordinal| u32::try_from(ordinal).ok())
                        .expect("an ordinal"),
                    ..Mark::default()
                })
                .collect();
            let task = listed::task_folder(case);
            let folders = (!case["folders"].is_null()).then(|| listed::folders(&case["folders"]));
            let made = reached(
                &scopes,
                &marks,
                task.as_ref(),
                folders.as_deref(),
                case["threadCwd"].as_str(),
            );
            let made: Vec<Value> = { made.into_iter() }
                .map(|one| json!({"path": one.path, "name": one.name, "cwd": one.cwd}))
                .collect();
            assert_eq!(Value::from(made), case["repositories"], "{}", case["name"]);
        }
    }

    #[test]
    fn a_turns_diff_has_the_sections_upstream_shows() {
        let all = expected();
        for case in cases(&all, "sections") {
            let made: Vec<Value> = { sections(&case["answer"], "Project").into_iter() }
                .map(|one| {
                    json!({
                        "key": one.key, "name": one.name, "repositoryPath": one.repository,
                        "relativePath": one.relative_path, "diff": one.patch,
                    })
                })
                .collect();
            assert_eq!(Value::from(made), case["sections"], "{}", case["name"]);
        }
        let cut = sections(&json!({"diff": "patch\n\n[truncated]"}), "Project");
        assert_eq!((cut[0].patch.as_str(), cut[0].cut), ("patch", true));
    }
}
