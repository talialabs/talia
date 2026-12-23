//! The repositories the open thread changed (`ThreadRepositorySections.tsx` and
//! `threadRepositories.ts`): which are listed, in which order, and what a row says of one.

use std::collections::{HashMap, HashSet};

use serde_json::Value;

use crate::commits::Status;
use crate::rewind::{Mark, Scope};
use crate::shortcuts::page::collate;

/// How many are listed before it is asked for more.
pub const VISIBLE: usize = 4;

/// The session may read the server's folders, which the list to add from comes from.
pub const READ_FOLDERS: &str = "filesystem:read";

/// Why it is listed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Origin {
    /// Added by hand: it can be removed from the list again.
    Pinned,
    #[default]
    Changed,
}

/// One added by hand. Kept for as long as the app runs, as the web app keeps it for a session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pinned {
    pub path: String,
    pub name: String,
}

/// A tracked folder of the project (`workspace.listFolders`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Folder {
    pub path: String,
    pub name: String,
    /// It has a history of its own, so it has Git state and actions.
    pub git: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Repository {
    /// The tracked folder, which names it.
    pub path: String,
    pub name: String,
    /// The folder its status and its Git actions are of.
    pub cwd: String,
    pub origin: Origin,
}

/// The last part of a path (`fileBasename`).
fn basename(path: &str) -> &str {
    let posix = path.starts_with('/');
    let separator = |c: char| c == '/' || !posix && c == '\\';
    let trimmed = path.trim_end_matches(separator);
    if trimmed.is_empty() {
        return path;
    }
    trimmed.rsplit(separator).next().unwrap_or(trimmed)
}

/// The tracked repositories with a checkpoint in the thread, by name and then path; with more
/// than one, the one a run changed last first (`threadChangedRepositories`). The thread's own
/// folder has its own Git controls and is left out.
#[must_use]
pub fn changed(scopes: &[Scope], marks: &[Mark], thread_cwd: Option<&str>) -> Vec<Repository> {
    let mut found: Vec<(&str, Repository)> = { scopes.iter() }
        .filter_map(|scope| {
            let path = scope.repository_path.clone()?;
            let name = scope.label.as_deref().unwrap_or(basename(&scope.cwd));
            let repository = Repository {
                path,
                name: name.to_owned(),
                cwd: scope.cwd.clone(),
                origin: Origin::Changed,
            };
            Some((scope.id.as_str(), repository))
        })
        .collect();
    found.sort_by(|(_, left), (_, right)| {
        collate(&left.name, &right.name).then_with(|| collate(&left.path, &right.path))
    });
    if found.len() > 1 {
        let mut last: HashMap<&str, u32> = HashMap::new();
        for mark in marks.iter().filter(|mark| mark.run.is_some()) {
            let latest = last.entry(mark.scope.as_str()).or_default();
            *latest = (*latest).max(mark.ordinal_in_scope);
        }
        // Stable: those that no run changed stay by name, at the end.
        found.sort_by_key(|(scope, _)| std::cmp::Reverse(last.get(scope).copied()));
    }
    let mut listed: Vec<Repository> = Vec::with_capacity(found.len());
    for (_, repository) in found {
        let there = listed.iter().any(|one| one.path == repository.path);
        if !there && thread_cwd != Some(repository.path.as_str()) {
            listed.push(repository);
        }
    }
    listed
}

/// What is listed, all of it: the pinned ones in the order they were added, then those the
/// thread changed (`threadRepositorySections`). `changed` is [`changed`]'s. A thread that
/// reaches no tracked repository lists no pin.
#[must_use]
pub fn sections(
    changed: Vec<Repository>,
    pinned: &[Pinned],
    thread_cwd: Option<&str>,
    reaches_tracked: bool,
) -> Vec<Repository> {
    let pinned = pinned.iter().filter(|_| reaches_tracked);
    let pinned = pinned.map(|one| Repository {
        path: one.path.clone(),
        name: one.name.clone(),
        cwd: one.path.clone(),
        origin: Origin::Pinned,
    });
    let mut seen: HashSet<String> = thread_cwd.into_iter().map(str::to_owned).collect();
    let both = pinned.chain(changed);
    both.filter(|one| seen.insert(one.path.clone())).collect()
}

/// `answer` is that of `workspace.listFolders`.
#[must_use]
pub fn folders(answer: &Value) -> Vec<Folder> {
    let folders = answer["folders"].as_array().map(Vec::as_slice);
    let text = |one: &Value, key: &str| one[key].as_str().unwrap_or_default().to_owned();
    { folders.unwrap_or_default().iter() }
        .map(|one| Folder {
            path: text(one, "path"),
            name: text(one, "name"),
            git: one["state"] == "git",
        })
        .collect()
}

/// Those that can still be added: not the thread's own folder, not listed yet
/// (`pinnableThreadRepositories`).
#[must_use]
pub fn pinnable(
    folders: &[Folder],
    listed: &[Repository],
    thread_cwd: Option<&str>,
) -> Vec<Pinned> {
    let listed: HashSet<&str> = listed.iter().map(|one| one.path.as_str()).collect();
    { folders.iter() }
        .filter(|one| one.git && thread_cwd != Some(one.path.as_str()))
        .filter(|one| !listed.contains(one.path.as_str()))
        .map(|one| Pinned {
            path: one.path.clone(),
            name: one.name.clone(),
        })
        .collect()
}

/// The second line of a row: the branch, or why there is none. `problem` is why there is no
/// status.
#[must_use]
pub fn subtitle(status: Option<&Status>, problem: Option<&str>) -> String {
    match status {
        None => problem.unwrap_or_default().to_owned(),
        Some(status) if !status.is_repo => "Not a Git repository".to_owned(),
        Some(status) => status
            .ref_name
            .clone()
            .unwrap_or_else(|| "Detached HEAD".to_owned()),
    }
}

#[cfg(test)]
mod tests {
    use serde::Deserialize;
    use serde_json::json;

    use super::*;

    #[test]
    fn repositories_are_listed_and_ordered_as_upstream_does() {
        let cases: Value = serde_json::from_str(include_str!(
            "../../tests/upstream/expected/thread-repositories.json"
        ))
        .expect("json");
        let cases = cases.as_array().expect("cases");
        assert!(cases.len() > 5);
        for case in cases {
            let name = &case["name"];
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
            let text = |one: &Value, key: &str| one[key].as_str().expect(key).to_owned();
            let listed = |part: &str| -> Vec<Repository> {
                let entries = case[part].as_array().expect("entries").iter();
                entries
                    .map(|one| Repository {
                        path: text(one, "path"),
                        name: text(one, "name"),
                        cwd: text(one, "cwd"),
                        origin: match one["origin"].as_str() {
                            Some("pinned") => Origin::Pinned,
                            _ => Origin::Changed,
                        },
                    })
                    .collect()
            };
            let mut wanted = listed("visible");
            wanted.extend(listed("hidden"));
            let cwd = case["threadCwd"].as_str();
            let pinned: Vec<Pinned> = { case["pinned"].as_array().expect("pins").iter() }
                .map(|one| Pinned {
                    path: text(one, "repositoryPath"),
                    name: text(one, "name"),
                })
                .collect();
            let reaches = case["reachesTracked"].as_bool().expect("whether it does");
            let made = sections(changed(&scopes, &marks, cwd), &pinned, cwd, reaches);
            assert_eq!(made, wanted, "{name}");
            let offered: Vec<Value> = pinnable(&folders(&case["folders"]), &made, cwd)
                .into_iter()
                .map(|one| json!({"repositoryPath": one.path, "name": one.name}))
                .collect();
            assert_eq!(Value::from(offered), case["pinnable"], "{name}: to add");
        }
    }

    #[test]
    fn a_row_says_its_branch_or_why_it_has_none() {
        let mut status = Status {
            is_repo: true,
            ref_name: Some("main".to_owned()),
            ..Status::default()
        };
        assert_eq!(subtitle(Some(&status), None), "main");
        status.ref_name = None;
        assert_eq!(subtitle(Some(&status), None), "Detached HEAD");
        status.is_repo = false;
        assert_eq!(subtitle(Some(&status), None), "Not a Git repository");
        assert_eq!(subtitle(None, Some("gone")), "gone");
        assert_eq!(subtitle(None, None), "");
    }
}
