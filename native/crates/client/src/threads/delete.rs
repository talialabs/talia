//! Deleting a thread, and the worktree only it used. Both take something away for good, so what
//! decides is here, in one place (`useThreadActions.ts`, `worktreeCleanup.ts`).
//!
//! The server detaches the agent's sessions and deletes the side chats and subagents with the
//! thread.

use serde_json::{Value, json};

#[must_use]
pub fn delete(command: &str, thread: &str) -> Value {
    json!({"type": "thread.delete", "commandId": command, "threadId": thread})
}

/// The payload of `orchestration.getWorktreeThreadIds`: every thread that uses the folder, the
/// archived ones too.
#[must_use]
pub fn occupants(worktree: &str) -> Value {
    json!({"worktreePath": worktree})
}

/// The payload of `orchestration.getThreadFamily`: the thread and what hangs on it.
#[must_use]
pub fn family_of(thread: &str) -> Value {
    json!({"threadId": thread})
}

/// The side chats and subagents, nested ones too, that are deleted with `thread`
/// (`liveDeletionCascadeIds`). `answer` is the server's to [`family_of`], which names no archived
/// thread: `archived` are those that hang on another, as (child, parent).
#[must_use]
pub fn goes_along<'a>(
    answer: &'a Value,
    thread: &str,
    archived: impl Iterator<Item = (&'a str, &'a str)>,
) -> Vec<String> {
    let family = answer["threads"].as_array().map_or(&[][..], Vec::as_slice);
    let named = family.iter().filter_map(|member| {
        let lineage = &member["lineage"];
        let goes = lineage["sideChat"] == true || lineage["relationshipToParent"] == "subagent";
        let child = member["id"].as_str().filter(|_| goes)?;
        Some((child, lineage["parentThreadId"].as_str()?))
    });
    let hanging: Vec<(&str, &str)> = named.chain(archived).collect();
    let mut found = vec![thread.to_owned()];
    let mut at = 0;
    while let Some(parent) = found.get(at).cloned() {
        for (child, _) in hanging.iter().filter(|(_, on)| *on == parent) {
            if !found.iter().any(|one| one == child) {
                found.push((*child).to_owned());
            }
        }
        at += 1;
    }
    found.remove(0);
    found
}

/// Whether the server's answer to [`occupants`] has `thread` among those in the folder: where it
/// does not, it speaks of another folder than the thread's.
#[must_use]
pub fn names(answer: &Value, thread: &str) -> bool {
    let ids = answer["threadIds"].as_array();
    ids.is_some_and(|ids| ids.iter().any(|id| id == thread))
}

/// Whether deleting `thread` leaves its worktree to nobody, so that the user may be asked whether
/// it goes too. `along` are the threads deleted with it ([`goes_along`]), `answer` is the server's
/// to [`occupants`]; `projects` are the projects' folders. Any doubt keeps the folder.
#[must_use]
pub fn orphaned<'a>(
    worktree: &str,
    thread: &str,
    along: &[String],
    answer: &Value,
    mut projects: impl Iterator<Item = &'a str>,
) -> bool {
    let Some(ids) = answer["threadIds"].as_array() else {
        return false;
    };
    let alone = ids.iter().all(|id| {
        id.as_str()
            .is_some_and(|id| id == thread || along.iter().any(|one| one == id))
    });
    !worktree.trim().is_empty() && alone && !projects.any(|project| inside(worktree, project))
}

/// Whether `folder` is `root` or in it.
fn inside(root: &str, folder: &str) -> bool {
    let root = root.trim_end_matches(['/', '\\']);
    let folder = folder.trim_end_matches(['/', '\\']);
    let rest = folder.strip_prefix(root);
    rest.is_some_and(|rest| rest.is_empty() || rest.starts_with(['/', '\\']))
}

/// Whether the server removes a project's worktrees itself once their last thread is deleted, so
/// that nothing is asked (`resolveWorktreeCleanup`). `config` is the server's configuration.
#[must_use]
pub fn removed_by_server(config: &Value, project: &str) -> bool {
    let settings = &config["settings"];
    let mut policy = &settings["projectSettingsOverrides"][project]["worktreeCleanup"];
    if policy.is_null() {
        policy = &settings["worktreeCleanup"];
    }
    match policy["mode"].as_str() {
        Some("custom") => policy["rules"]["worktreeOnDelete"] == true,
        Some("off") => false,
        _ => settings["storageCleanup"]["worktreeOnDelete"] == true,
    }
}

/// Whether `root` is the folder of the threads that have no project: its worktree is never asked
/// about (`isScratchProject`).
#[must_use]
pub fn scratch(config: &Value, root: &str) -> bool {
    let scratch = config["scratchWorkspaceRoot"].as_str();
    scratch.is_some_and(|scratch| {
        scratch.trim_end_matches(['/', '\\']) == root.trim_end_matches(['/', '\\'])
    })
}

/// The payload of `vcs.removeWorktree`, run in the project's folder. Not forced: the server keeps
/// a folder with changes that are in no commit.
#[must_use]
pub fn remove_worktree(project: &str, worktree: &str) -> Value {
    json!({"cwd": project, "path": worktree, "force": false})
}

/// The name of a worktree as the question shows it (`formatWorktreePathForDisplay`).
#[must_use]
pub fn worktree_name(path: &str) -> &str {
    let trimmed = path.trim().trim_end_matches(['/', '\\']);
    let last = trimmed.rsplit(['/', '\\']).next().unwrap_or_default();
    if last.is_empty() { path } else { last }
}

#[cfg(test)]
mod tests {
    use talia_contracts_rpc::OrchestrationV2Command as Command;

    use super::*;

    #[test]
    fn the_contract_reads_the_command() {
        serde_json::from_value::<Command>(delete("command:1", "thread:1")).unwrap();
    }

    #[test]
    fn side_chats_and_subagents_go_along_also_their_own() {
        let member = |id: &str, parent: &str, kind: &str, side: bool| {
            json!({"id": id, "lineage": {"parentThreadId": parent,
                "relationshipToParent": kind, "sideChat": side}})
        };
        let answer = json!({"threads": [
            member("deeper", "agent", "subagent", false),
            member("agent", "t", "subagent", false),
            member("aside", "t", "fork", true),
            member("fork", "t", "fork", false),
            member("elsewhere", "other", "subagent", false),
        ]});
        let none = std::iter::empty();
        assert_eq!(
            goes_along(&answer, "t", none.clone()),
            ["agent", "aside", "deeper"]
        );
        assert!(goes_along(&json!({}), "t", none).is_empty());
        // The archived ones are not in the answer, and hang on those that are and on each other.
        let archived = [("old", "aside"), ("older", "old"), ("far", "other")];
        assert_eq!(
            goes_along(&answer, "t", archived.into_iter()),
            ["agent", "aside", "deeper", "old", "older"]
        );
    }

    #[test]
    fn a_worktree_the_server_removes_is_not_asked_about() {
        let custom =
            |remove: bool| json!({"mode": "custom", "rules": {"worktreeOnDelete": remove}});
        let config = json!({"settings": {
            "storageCleanup": {"worktreeOnDelete": true},
            "projectSettingsOverrides": {
                "off": {"worktreeCleanup": {"mode": "off"}},
                "keeps": {"worktreeCleanup": custom(false)},
                "unsaid": {},
            },
        }});
        assert!(removed_by_server(&config, "unsaid"));
        assert!(removed_by_server(&config, "other"));
        assert!(!removed_by_server(&config, "off"));
        assert!(!removed_by_server(&config, "keeps"));
        let config = json!({"settings": {"worktreeCleanup": custom(true)}});
        assert!(removed_by_server(&config, "other"));
        assert!(!removed_by_server(&Value::Null, "other"));
        let config = json!({"scratchWorkspaceRoot": "/home/scratch/"});
        assert!(scratch(&config, "/home/scratch"));
        assert!(!scratch(&config, "/code/lighthouse"));
        assert!(!scratch(&Value::Null, ""));
    }

    #[test]
    fn a_worktree_goes_only_if_nobody_else_can_be_in_it() {
        let projects = ["/code/lighthouse"];
        let ask = |worktree: &str, ids: Value| {
            let answer = json!({"threadIds": ids});
            let along = ["side".to_owned()];
            orphaned(worktree, "t", &along, &answer, projects.into_iter())
        };
        assert!(ask("/trees/lamp", json!(["t"])));
        assert!(ask("/trees/lamp", json!([])));
        assert!(!ask("/trees/lamp", json!(["t", "other"])));
        // Its side chat goes with it, so it is nobody else.
        assert!(ask("/trees/lamp", json!(["t", "side"])));
        assert!(!ask("", json!([])));
        // A project's own folder, or one with a project in it.
        assert!(!ask("/code/lighthouse", json!(["t"])));
        assert!(!ask("/code", json!(["t"])));
        assert!(ask("/code/light", json!(["t"])));
        // No answer: the folder stays.
        assert!(!orphaned(
            "/trees/lamp",
            "t",
            &[],
            &json!({}),
            projects.into_iter()
        ));
        assert_eq!(worktree_name("/trees/lamp/"), "lamp");
    }
}
