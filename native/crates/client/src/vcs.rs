//! A checkout's branch and the lines it has changed: of `subscribeVcsStatus`, and, as the web app
//! does (`resolveChangesTotals`), of the files of `review.getDiffPreview` once it has answered.

use serde_json::Value;

use crate::wire::{Lines, VcsLocal};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Changes {
    /// The folder these are of. The last one followed stays on show until the next one's status
    /// arrives, so a view asks before it takes them for the open thread's.
    pub cwd: String,
    /// The branch that is checked out.
    pub branch: Option<String>,
    /// Something in the folder is not committed.
    pub dirty: bool,
    /// The branch the lines are counted against; none for what is not committed.
    pub base: Option<String>,
    pub insertions: u64,
    pub deletions: u64,
    /// Another one when the diff may say something else (`branchChangesStatusRevision`).
    pub revision: String,
}

/// What a status says that changes what the diff against the base would say
/// (`branchChangesStatusRevision`).
pub(crate) fn revision(local: &VcsLocal) -> String {
    let lines = |lines: &Lines| {
        let files = (&lines.files_digest, lines.file_count);
        format!(
            "{:?} {} {} {files:?}",
            lines.base_ref, lines.insertions, lines.deletions
        )
    };
    format!(
        "{:?} {:?} {} {:?}",
        local.ref_name,
        local.head_sha,
        lines(&local.working_tree),
        local.branch_changes.as_ref().map(lines)
    )
}

/// The request for the diff of a folder's branch against its base, without its patches.
pub(crate) fn preview_request(cwd: &str) -> Value {
    serde_json::json!({
        "cwd": cwd, "ignoreWhitespace": true, "metadataOnly": true,
        "sourceKind": "branch-range",
    })
}

/// The counts of the files of the branch's diff, if the answer lists them.
pub(crate) fn preview(answer: &Value) -> Option<(Option<String>, u64, u64)> {
    let sources = answer.get("sources")?.as_array()?;
    let branch = { sources.iter() }.find(|source| source["kind"] == "branch-range")?;
    let files = branch.get("files")?.as_array()?;
    let sum = |key: &str| files.iter().filter_map(|file| file[key].as_u64()).sum();
    let base = branch["baseRef"].as_str().map(str::to_owned);
    Some((base, sum("additions"), sum("deletions")))
}

/// Which of the two counts the web app shows (`resolveChangesTotals`): the branch's against its
/// base where it has any, else the uncommitted ones where there are any, else the branch's zeros.
pub(crate) fn changes(local: VcsLocal) -> Option<Changes> {
    if !local.is_repo {
        return None;
    }
    let revision = revision(&local);
    let some = |lines: &Lines| lines.insertions > 0 || lines.deletions > 0;
    let selected = match local.branch_changes {
        Some(branch) if some(&branch) => branch,
        _ if some(&local.working_tree) => local.working_tree,
        Some(branch) => branch,
        None => local.working_tree,
    };
    Some(Changes {
        cwd: String::new(),
        branch: local.ref_name,
        dirty: local.has_working_tree_changes,
        base: selected.base_ref,
        insertions: selected.insertions,
        deletions: selected.deletions,
        revision,
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn the_files_of_the_branch_say_what_it_changed() {
        let answer = json!({"sources": [
            {"kind": "working-tree", "baseRef": "HEAD", "files": [{"additions": 9, "deletions": 9}]},
            {"kind": "branch-range", "baseRef": "main",
             "files": [{"additions": 3, "deletions": 1}, {"additions": 2, "deletions": 0}]},
        ]});
        assert_eq!(preview(&answer), Some((Some("main".to_owned()), 5, 1)));
        assert_eq!(
            preview(&json!({"sources": [{"kind": "branch-range"}]})),
            None
        );
    }

    #[test]
    fn the_branch_counts_unless_only_the_tree_has_lines() {
        let of = |tree: u64, branch: u64| {
            let local = json!({
                "isRepo": true,
                "workingTree": {"insertions": tree, "deletions": 0},
                "branchChanges": {"baseRef": "main", "insertions": branch, "deletions": 0},
            });
            let changes = changes(serde_json::from_value(local).unwrap()).unwrap();
            (changes.base, changes.insertions)
        };
        let main = || Some("main".to_owned());
        assert_eq!(of(2, 5), (main(), 5));
        assert_eq!(of(2, 0), (None, 2));
        assert_eq!(of(0, 0), (main(), 0));
    }
}
