//! What the menu and the question about the default branch offer (`buildMenuItems`,
//! `buildSyncMenuItems` and `resolveDefaultBranchActionDialogCopy`).

use super::{Stacked, Status, Term};

/// One row of the menu.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    pub label: String,
    /// Why it cannot be chosen; none when it can.
    pub why: Option<String>,
}

impl Item {
    fn new(label: impl Into<String>, why: Option<String>) -> Self {
        Self {
            label: label.into(),
            why,
        }
    }
}

/// The menu's rows, in this order. An item that is none is not listed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Items {
    pub commit: Option<Item>,
    pub commit_push: Option<Item>,
    pub push: Option<Item>,
    pub pull: Option<Item>,
    pub create: Option<Item>,
    pub sync: Option<Item>,
}

const CLEAN: &str = "Worktree is clean. Make changes before committing.";
const NO_ORIGIN: &str = "Add an \"origin\" remote before pushing.";
const DIVERGED: &str = "Branch has diverged from upstream. Rebase/merge first.";
const UP_TO_DATE: &str = "Branch is up to date. No action needed.";
/// Why nothing can be chosen while an action goes on.
pub const BUSY: &str = "Git action in progress.";

impl Items {
    #[must_use]
    pub fn of(status: Option<&Status>, busy: bool) -> Self {
        let Some(status) = status else {
            return Self::default();
        };
        let term = status.term();
        let remote = status.has_primary_remote;
        let detached = status.ref_name.is_none();
        let ahead = status.ahead > 0;
        let behind = status.behind > 0;
        let busy = busy.then(|| BUSY.to_owned());
        let detached_first =
            || detached.then(|| "Detached HEAD: check out a branch first.".to_owned());

        let commit = (!status.has_changes).then(|| CLEAN.to_owned());
        let commit = Item::new("Commit", busy.clone().or(commit));

        // Rows against the upstream branch.
        let commit_push = (remote || status.has_upstream).then(|| {
            let why = if !status.has_changes {
                Some(CLEAN.to_owned())
            } else if behind {
                Some("Branch is behind upstream. Pull first.".to_owned())
            } else if !status.has_upstream && !remote {
                Some(NO_ORIGIN.to_owned())
            } else {
                None
            };
            Item::new(
                "Commit & push",
                busy.clone().or_else(detached_first).or(why),
            )
        });
        let against = |label: &str, why: Option<&str>| {
            let why = why.map(str::to_owned);
            Item::new(label, busy.clone().or_else(detached_first).or(why))
        };
        let pull = status.has_upstream.then(|| {
            let why = if ahead && behind {
                Some(DIVERGED)
            } else if !behind {
                Some("Already up to date with upstream.")
            } else if status.has_changes {
                Some("Commit or stash local changes before pulling.")
            } else {
                None
            };
            against("Pull", why)
        });
        let sync = status.has_upstream.then(|| {
            let why = if ahead && behind {
                Some(DIVERGED)
            } else if !ahead && !behind {
                Some(UP_TO_DATE)
            } else if status.has_changes {
                Some("Commit or stash local changes before syncing.")
            } else {
                None
            };
            against("Sync ref", why)
        });

        if !remote {
            return Self {
                commit: Some(commit),
                commit_push,
                pull,
                sync,
                push: None,
                create: None,
            };
        }

        let push = {
            let can = !detached && !behind && ahead;
            let why = (!can || busy.is_some()).then(|| {
                busy.clone().unwrap_or_else(|| {
                    if detached {
                        "Detached HEAD: check out a branch before pushing."
                    } else if behind {
                        "Branch is behind upstream. Pull/rebase before pushing."
                    } else {
                        "No local commits to push."
                    }
                    .to_owned()
                })
            });
            Item::new("Push", why)
        };
        let create = (!status.open_request).then(|| {
            let past_default = status.ahead_of_default.unwrap_or(status.ahead) > 0;
            let can = !detached && past_default && !behind;
            let why = (!can || busy.is_some()).then(|| {
                busy.clone()
                    .unwrap_or_else(|| create_why(term, detached, past_default))
            });
            Item::new(format!("Create {}", term.short()), why)
        });
        Self {
            commit: Some(commit),
            commit_push,
            push: Some(push),
            pull,
            create,
            sync,
        }
    }
}

fn create_why(term: Term, detached: bool, past_default: bool) -> String {
    let term = term.long();
    if detached {
        format!("Detached HEAD: check out a branch before creating a {term}.")
    } else if !past_default {
        format!("No local commits to include in a {term}.")
    } else {
        format!("Branch is behind upstream. Pull/rebase before creating a {term}.")
    }
}

/// On the default branch these ask first.
#[must_use]
pub fn needs_confirmation(action: Stacked, on_default: bool) -> bool {
    on_default && action != Stacked::Commit
}

/// The question before an action on the default branch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Confirmation {
    pub title: String,
    pub description: String,
    /// The button that goes on here.
    pub go_on: String,
}

#[must_use]
pub fn confirmation(action: Stacked, branch: &str, commits: bool, term: Term) -> Confirmation {
    let (short, long) = (term.short(), term.long());
    let stay =
        "You can continue on this ref or create a feature ref and run the same action there.";
    let (title, will, go_on) = match (
        matches!(action, Stacked::Push | Stacked::CommitPush),
        commits,
    ) {
        (true, true) => (
            "Commit & push to default ref?".to_owned(),
            "commit and push changes".to_owned(),
            format!("Commit & push to {branch}"),
        ),
        (true, false) => (
            "Push to default ref?".to_owned(),
            "push local commits".to_owned(),
            format!("Push to {branch}"),
        ),
        (false, true) => (
            format!("Commit, push & create {short} from default ref?"),
            format!("commit, push, and create a {long}"),
            format!("Commit, push & create {short}"),
        ),
        (false, false) => (
            format!("Push & create {short} from default ref?"),
            format!("push local commits and create a {long}"),
            format!("Push & create {short}"),
        ),
    };
    Confirmation {
        title,
        description: format!("This action will {will} on \"{branch}\". {stay}"),
        go_on,
    }
}

/// Why "Check out feature branch & continue" cannot be pressed: the server names the branch from
/// the commit it makes, so the action must commit changes.
#[must_use]
pub fn feature_branch_unavailable(
    action: Stacked,
    branch: &str,
    has_changes: bool,
) -> Option<String> {
    let why = if !has_changes {
        "There are no changes to commit, so a feature branch can't be named."
    } else if matches!(action, Stacked::Push | Stacked::CreatePr) {
        "This action doesn't commit your changes, so a feature branch can't be named."
    } else {
        return None;
    };
    Some(format!(
        "{why} Create a branch yourself or continue on {branch}."
    ))
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    fn status(bits: u64, past_default: i64, provider: &str) -> Status {
        let on = |at: u32| bits & (1 << at) != 0;
        Status {
            is_repo: true,
            ref_name: (!on(1)).then(|| "topic".to_owned()),
            is_default_ref: on(2),
            has_primary_remote: on(3),
            has_changes: on(0),
            has_upstream: on(4),
            ahead: if on(5) { 2 } else { 0 },
            behind: u64::from(on(6)),
            ahead_of_default: u64::try_from(past_default).ok(),
            open_request: on(7),
            provider: Some(provider.to_owned()),
            ..Status::default()
        }
    }

    fn action(wire: &Value) -> Stacked {
        let all = [
            Stacked::Commit,
            Stacked::Push,
            Stacked::CreatePr,
            Stacked::CommitPush,
            Stacked::CommitPushPr,
        ];
        let found = all.into_iter().find(|one| wire == one.wire());
        found.expect("an action")
    }

    fn term(provider: &Value) -> Term {
        status(0, -1, provider.as_str().expect("a provider")).term()
    }

    #[test]
    fn upstreams_own_code_says_the_same() {
        let recorded: Value =
            serde_json::from_str(include_str!("../../tests/upstream/expected/commits.json"))
                .expect("recorded answers");
        let list = |name: &str| recorded[name].as_array().expect("a list").clone();
        let words = list("words");
        let cases = list("cases");
        assert!(cases.len() > 1000);
        for case in cases {
            let bits = case[0].as_u64().expect("bits");
            let past = case[1].as_i64().expect("a count");
            let status = status(bits, past, case[2].as_str().expect("a provider"));
            let items = Items::of(Some(&status), bits & (1 << 8) != 0);
            let rows = [
                items.commit,
                items.commit_push,
                items.push,
                items.pull,
                items.create,
                items.sync,
            ];
            for (at, row) in rows.iter().enumerate() {
                let ours = row
                    .as_ref()
                    .map_or(Value::Null, |row| json!([row.label, row.why]));
                let index = case[3 + at].as_i64().expect("an index");
                let theirs = usize::try_from(index).map_or(Value::Null, |at| words[at].clone());
                assert_eq!(ours, theirs, "row {at} of {case}");
            }
        }
        for one in list("titles") {
            assert_eq!(action(&one[0]).title(term(&one[1])), one[2], "{one}");
        }
        for one in list("questions") {
            let commits = one[2].as_bool().expect("a yes or no");
            let ours = confirmation(action(&one[0]), "main", commits, term(&one[1]));
            let ours = json!([ours.title, ours.description, ours.go_on]);
            assert_eq!(ours, json!([one[3], one[4], one[5]]), "{one}");
        }
        for one in list("branches") {
            let changes = one[1].as_bool().expect("a yes or no");
            let ours = feature_branch_unavailable(action(&one[0]), "main", changes);
            assert_eq!(json!(ours), one[2], "{one}");
        }
        for one in list("asks") {
            assert_eq!(needs_confirmation(action(&one[0]), true), one[1], "{one}");
            assert!(!needs_confirmation(action(&one[0]), false));
        }
    }
}
