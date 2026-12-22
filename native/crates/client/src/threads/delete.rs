//! Deleting a thread, and the worktree only it used. Both take something away for good, so what
//! decides is here, in one place (`useThreadActions.ts`, `worktreeCleanup.ts`).
//!
//! The server detaches the agent's sessions and deletes the side chats with the thread.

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

/// Whether deleting `thread` leaves its worktree to nobody, so that the user may be asked whether
/// it goes too. `answer` is the server's to [`occupants`]; `projects` are the projects' folders.
/// Removing forces, with everything in the folder: any doubt keeps it.
#[must_use]
pub fn orphaned<'a>(
    worktree: &str,
    thread: &str,
    answer: &Value,
    mut projects: impl Iterator<Item = &'a str>,
) -> bool {
    let Some(ids) = answer["threadIds"].as_array() else {
        return false;
    };
    let alone = ids.iter().all(|id| id.as_str() == Some(thread));
    !worktree.trim().is_empty() && alone && !projects.any(|project| inside(worktree, project))
}

/// Whether `folder` is `root` or in it.
fn inside(root: &str, folder: &str) -> bool {
    let root = root.trim_end_matches(['/', '\\']);
    let folder = folder.trim_end_matches(['/', '\\']);
    let rest = folder.strip_prefix(root);
    rest.is_some_and(|rest| rest.is_empty() || rest.starts_with(['/', '\\']))
}

/// The payload of `vcs.removeWorktree`, run in the project's folder.
#[must_use]
pub fn remove_worktree(project: &str, worktree: &str) -> Value {
    json!({"cwd": project, "path": worktree, "force": true})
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
    fn a_worktree_goes_only_if_nobody_else_can_be_in_it() {
        let projects = ["/code/lighthouse"];
        let ask = |worktree: &str, ids: Value| {
            let answer = json!({"threadIds": ids});
            orphaned(worktree, "t", &answer, projects.into_iter())
        };
        assert!(ask("/trees/lamp", json!(["t"])));
        assert!(ask("/trees/lamp", json!([])));
        assert!(!ask("/trees/lamp", json!(["t", "other"])));
        assert!(!ask("", json!([])));
        // A project's own folder, or one with a project in it.
        assert!(!ask("/code/lighthouse", json!(["t"])));
        assert!(!ask("/code", json!(["t"])));
        assert!(ask("/code/light", json!(["t"])));
        // No answer: the folder stays.
        assert!(!orphaned(
            "/trees/lamp",
            "t",
            &json!({}),
            projects.into_iter()
        ));
        assert_eq!(worktree_name("/trees/lamp/"), "lamp");
    }
}
