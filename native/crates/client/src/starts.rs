//! Other ways to start a thread: without a project, from a pull request, in an earlier worktree: the
//! requests, and what their answers mean. The rules are the web app's `BranchToolbar.logic.ts`.

use serde_json::{Map, Value, json};

use crate::shell::ThreadRow;
use crate::threads::{Mode, Ref, Workspace, delete};
use crate::time::{Millis, millis};

pub mod approval;
pub mod projects;
pub mod pull;
pub mod repositories;

/// How many refs one page of the list has (`VCS_REF_LIST_LIMIT`).
pub const REFS: u64 = 100;

/// The words of the row that starts a thread without a project.
pub const NO_PROJECT: &str = "No project";

/// The payload of `projects.ensureScratch`, which answers the project's id.
#[must_use]
pub fn ensure_scratch() -> Value {
    json!({})
}

/// The folder of threads without a project, where the server has one.
#[must_use]
pub fn scratch_root(config: &Value) -> Option<&str> {
    config["scratchWorkspaceRoot"].as_str()
}

/// Whether `root` is a folder of threads without a project: the server's own, or the one that came
/// with an import. `talia import` leaves that one where it is, so the list then has two, and the
/// server names only its own.
#[must_use]
pub fn without_project(config: &Value, root: &str) -> bool {
    delete::scratch(config, root) || root.trim_end_matches('/').ends_with("/.t3/scratch")
}

/// The payload of `vcs.listRefs`: a page of the refs of `cwd` whose name matches `query`.
#[must_use]
pub fn list_refs(cwd: &str, query: &str, cursor: Option<u64>) -> Value {
    let mut payload = Map::new();
    payload.insert("cwd".into(), cwd.into());
    let query = new_ref_name(query);
    if !query.is_empty() {
        payload.insert("query".into(), query.into());
    }
    if let Some(cursor) = cursor {
        payload.insert("cursor".into(), cursor.into());
    }
    payload.insert("limit".into(), REFS.into());
    payload.into()
}

/// The payload that asks a worktree whether it still has the branch checked out.
#[must_use]
pub fn held_refs(worktree: &str, name: &str) -> Value {
    json!({"cwd": worktree, "query": name, "refKind": "local", "limit": 1})
}

/// The payload of `vcs.switchRef`.
#[must_use]
pub fn switch_ref(cwd: &str, name: &str) -> Value {
    json!({"cwd": cwd, "refName": name})
}

/// The payload of `vcs.createRef`, which also checks it out.
#[must_use]
pub fn create_ref(cwd: &str, name: &str) -> Value {
    json!({"cwd": cwd, "refName": name, "switchRef": true})
}

/// The name a new ref gets from what was typed (`sanitizeNewRefName`).
#[must_use]
pub fn new_ref_name(typed: &str) -> String {
    let space = |letter: char| matches!(letter, ' ' | '\t' | '\n' | '\r' | '\u{c}' | '\u{b}');
    let words: Vec<&str> = typed.split(space).filter(|word| !word.is_empty()).collect();
    words.join("-")
}

/// The local name of a remote ref (`deriveLocalBranchNameFromRemoteRef`).
#[must_use]
pub fn local_name<'a>(name: &'a str, remote: Option<&str>) -> &'a str {
    if let Some(remote) = remote.filter(|remote| !remote.is_empty())
        && let Some(rest) = name.strip_prefix(remote)
        && let Some(rest) = rest.strip_prefix('/')
    {
        return rest;
    }
    match name.find('/') {
        Some(first) if first > 0 && first != name.len() - 1 => &name[first + 1..],
        _ => name,
    }
}

/// Where picking a ref leads (`resolveBranchSelectionTarget`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    /// Where `vcs.switchRef` runs.
    pub cwd: String,
    /// The worktree the thread works in afterwards; none is the project's folder.
    pub worktree: Option<String>,
    /// The ref is checked out somewhere already.
    pub reuse: bool,
    /// The thread's folder stays what it is.
    pub stays: bool,
}

/// `root` is the top of the project's checkout, unknown until the server said it.
#[must_use]
pub fn selection_target(
    project: &str,
    root: Option<&str>,
    worktree: Option<&str>,
    picked: &Ref,
) -> Target {
    if let Some(held) = &picked.worktree {
        let own = match root {
            None => inside(project, held),
            Some(root) => trimmed(held) == trimmed(root),
        };
        let next = (!own).then(|| held.clone());
        return Target {
            cwd: held.clone(),
            stays: next.as_deref() == worktree,
            worktree: next,
            reuse: true,
        };
    }
    let next = worktree.filter(|_| !picked.is_default).map(str::to_owned);
    Target {
        cwd: next.clone().unwrap_or_else(|| project.to_owned()),
        stays: next.as_deref() == worktree,
        worktree: next,
        reuse: false,
    }
}

fn trimmed(path: &str) -> &str {
    path.trim_end_matches('/')
}

/// `path` is `root` or lies in it.
fn inside(path: &str, root: &str) -> bool {
    let (path, root) = (trimmed(path), trimmed(root));
    !root.is_empty()
        && path
            .strip_prefix(root)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// The mode a new thread has after a branch was picked for it
/// (`resolveDraftEnvModeAfterBranchChange`).
#[must_use]
pub fn mode_after(next: Option<&str>, current: Option<&str>, effective: Mode) -> Mode {
    if next.is_some() || (effective == Mode::Worktree && current.is_none()) {
        Mode::Worktree
    } else {
        Mode::Checkout
    }
}

/// Where a new thread works, from what was chosen for it: `worktree` in the sense of the mode, and
/// `held` the worktree of an earlier thread that it takes. None while a new worktree has no base
/// (`planComposerTurn`, then `startTurn`).
#[must_use]
pub fn strategy(
    worktree: bool,
    held: Option<&str>,
    branch: Option<&str>,
    repo: bool,
    from_origin: bool,
) -> Option<Workspace> {
    let branch = branch.map(str::to_owned);
    if let Some(path) = held {
        let path = path.to_owned();
        return Some(Workspace::Existing { path, branch });
    }
    // Without a repository the thread works in its folder (`resolveSendEnvMode`).
    if !worktree || !repo {
        return Some(Workspace::Checkout { branch });
    }
    branch.map(|base| Workspace::Worktree { base, from_origin })
}

/// The worktree the project's last thread worked in (`resolvePreviousWorktreeSeed`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Previous {
    pub path: String,
    pub branch: Option<String>,
    pub updated: Millis,
}

impl Previous {
    /// The words of its menu entry (`PreviousWorktreeMeta` and the label beside it).
    #[must_use]
    pub fn name(&self) -> &str {
        self.branch.as_deref().unwrap_or(&self.path)
    }
}

/// `threads` are the project's; `current` is the worktree the new thread has chosen already.
#[must_use]
pub fn previous_worktree<'a>(
    threads: impl Iterator<Item = &'a ThreadRow>,
    project: &str,
    current: Option<&str>,
) -> Option<Previous> {
    let mut latest: Option<Previous> = None;
    for row in threads.filter(|row| row.project_id == project && row.worktree) {
        if row.cwd.is_empty() || Some(row.cwd.as_str()) == current {
            continue;
        }
        let Some(updated) = millis(&row.marks.updated) else {
            continue;
        };
        if latest.as_ref().is_none_or(|one| updated > one.updated) {
            latest = Some(Previous {
                path: row.cwd.clone(),
                branch: row.branch.clone(),
                updated,
            });
        }
    }
    latest
}

/// How many files a folder has changed, from the answer of `vcs.refreshStatus`; and the top of its
/// checkout.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Folder {
    pub changed: Option<usize>,
    pub root: Option<String>,
    /// The kind and the name of the forge its remote is on.
    pub provider: Option<(String, String)>,
}

impl Folder {
    #[must_use]
    pub fn read(status: &Value) -> Self {
        if status["isRepo"] != json!(true) {
            return Self::default();
        }
        let tree = &status["workingTree"];
        let forge = &status["sourceControlProvider"];
        let name = forge["name"].as_str().unwrap_or_default();
        Self {
            provider: forge["kind"]
                .as_str()
                .map(|kind| (kind.to_owned(), name.to_owned())),
            changed: tree["files"].as_array().map(Vec::len),
            root: tree["rootPath"].as_str().map(str::to_owned),
        }
    }
}

/// "no changes" or "3 files changed", under a worktree of the menu.
#[must_use]
pub fn changed_words(changed: usize) -> String {
    match changed {
        0 => "no changes".to_owned(),
        1 => "1 file changed".to_owned(),
        many => format!("{many} files changed"),
    }
}

/// The local refs first, then the remote ones, each as the server has them
/// (`orderRefNamesByGroup`), under the name of their group.
#[must_use]
pub fn grouped(refs: &[Ref]) -> Vec<(&'static str, Vec<&Ref>)> {
    let of = |remote: bool| refs.iter().filter(move |one| one.remote == remote);
    [("Local", of(false)), ("Remote", of(true))]
        .into_iter()
        .map(|(name, refs)| (name, refs.collect::<Vec<_>>()))
        .filter(|(_, refs)| !refs.is_empty())
        .collect()
}

/// The word beside a ref that is checked out (`BranchPickerRefItem`).
#[must_use]
pub fn badge(one: &Ref, project: &str) -> Option<&'static str> {
    if one.current {
        return Some("current");
    }
    let elsewhere = one.worktree.as_deref().is_some_and(|held| held != project);
    elsewhere.then_some("worktree")
}

#[cfg(test)]
mod tests;
