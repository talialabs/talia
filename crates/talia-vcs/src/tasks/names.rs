//! One branch name for every repository of a task folder.

use std::collections::HashSet;

/// Git stores branches as files, so a name also collides with one that it
/// nests under or contains.
pub(crate) fn collides(existing: &str, candidate: &str) -> bool {
    let under = |name: &str, folder: &str| {
        name.strip_prefix(folder)
            .is_some_and(|rest| rest.starts_with('/'))
    };
    existing == candidate || under(existing, candidate) || under(candidate, existing)
}

/// Whether some repository has a branch that `branch` would nest under. On a
/// file system that ignores case, names differing in case collide too.
pub(crate) fn nests_under_any(branch: &str, names: &[Vec<String>]) -> bool {
    let key = branch.to_lowercase();
    names.iter().flatten().any(|existing| {
        key.strip_prefix(&existing.to_lowercase())
            .is_some_and(|rest| rest.starts_with('/'))
    })
}

/// `branch`, or with a number after it, free in every list.
pub(crate) fn free_branch_name(branch: &str, names: &[Vec<String>]) -> String {
    // A name under a branch is blocked with every number, so it is made flat.
    let desired = if nests_under_any(branch, names) {
        branch.replace('/', "-")
    } else {
        branch.to_owned()
    };
    let taken: HashSet<String> = names.iter().flatten().map(|n| n.to_lowercase()).collect();
    let base = desired.to_lowercase();
    // Also a name that others are under is taken.
    let under = format!("{base}/");
    let parents: HashSet<String> = taken
        .iter()
        .filter_map(|name| name.strip_prefix(&under))
        .map(|_| base.clone())
        .collect();
    let mut candidate = base.clone();
    let mut suffix = 2;
    while taken.contains(&candidate) || parents.contains(&candidate) {
        candidate = format!("{base}-{suffix}");
        suffix += 1;
    }
    // The requested spelling stays; only the number comes from the search.
    format!("{desired}{}", &candidate[base.len()..])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lists(names: &[&str]) -> Vec<Vec<String>> {
        vec![names.iter().map(|name| (*name).to_owned()).collect()]
    }

    #[test]
    fn a_name_is_free_in_every_repository() {
        assert_eq!(free_branch_name("t3/a", &lists(&[])), "t3/a");
        assert_eq!(free_branch_name("t3/a", &lists(&["T3/A"])), "t3/a-2");
        assert_eq!(
            free_branch_name("t3/a", &lists(&["t3/a", "t3/a-2"])),
            "t3/a-3"
        );
        assert_eq!(free_branch_name("t3/a", &lists(&["t3"])), "t3-a");
        assert_eq!(free_branch_name("Fix", &lists(&["fix/b"])), "Fix-2");
    }
}
