//! The repositories the open thread changed (`ThreadRepositorySections.tsx` and
//! `threadRepositories.ts`): which are listed, in which order, and what a row says of one.

use std::collections::HashMap;

use crate::commits::Status;
use crate::rewind::{Mark, Scope};
use crate::shortcuts::page::collate;

/// How many are listed before it is asked for more.
pub const VISIBLE: usize = 4;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Repository {
    /// The tracked folder, which names it.
    pub path: String,
    pub name: String,
    /// The folder its status and its Git actions are of.
    pub cwd: String,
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
    use serde_json::Value;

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
            let listed = |part: &str| -> Vec<Repository> {
                let entries = case[part].as_array().expect("entries").iter();
                let text = |one: &Value, key: &str| one[key].as_str().expect(key).to_owned();
                entries
                    .map(|one| Repository {
                        path: text(one, "path"),
                        name: text(one, "name"),
                        cwd: text(one, "cwd"),
                    })
                    .collect()
            };
            let mut wanted = listed("visible");
            wanted.extend(listed("hidden"));
            let made = changed(&scopes, &marks, case["threadCwd"].as_str());
            assert_eq!(made, wanted, "{name}");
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
