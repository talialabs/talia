//! A checkout's branch and the lines it has changed, of `subscribeVcsStatus`.

use crate::wire::{Lines, VcsLocal};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Changes {
    /// The branch that is checked out.
    pub branch: Option<String>,
    /// The branch the lines are counted against; none for what is not committed.
    pub base: Option<String>,
    pub insertions: u64,
    pub deletions: u64,
}

/// Which of the two counts the web app shows (`resolveChangesTotals`): the branch's against its
/// base where it has any, else the uncommitted ones where there are any, else the branch's zeros.
pub(crate) fn changes(local: VcsLocal) -> Option<Changes> {
    if !local.is_repo {
        return None;
    }
    let some = |lines: &Lines| lines.insertions > 0 || lines.deletions > 0;
    let selected = match local.branch_changes {
        Some(branch) if some(&branch) => branch,
        _ if some(&local.working_tree) => local.working_tree,
        Some(branch) => branch,
        None => local.working_tree,
    };
    Some(Changes {
        branch: local.ref_name,
        base: selected.base_ref,
        insertions: selected.insertions,
        deletions: selected.deletions,
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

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
