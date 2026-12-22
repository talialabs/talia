//! What the button, the menu and the question about the default branch offer
//! (`resolveQuickAction`, `buildMenuItems`, `buildSyncMenuItems` and
//! `resolveDefaultBranchActionDialogCopy`).

use super::{Stacked, Status, Term};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QuickKind {
    Run(Stacked),
    Pull,
    /// "Publish repository".
    Publish,
    /// Nothing to do; [`Quick::why`] says why.
    Hint,
}

/// The one button.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Quick {
    pub label: String,
    pub kind: QuickKind,
    /// Why it cannot be pressed.
    pub why: Option<String>,
}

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
const BUSY: &str = "Git action in progress.";

impl Quick {
    fn run(label: impl Into<String>, action: Stacked) -> Self {
        Self {
            label: label.into(),
            kind: QuickKind::Run(action),
            why: None,
        }
    }

    fn hint(label: impl Into<String>, why: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            kind: QuickKind::Hint,
            why: Some(why.into()),
        }
    }

    fn publish() -> Self {
        Self {
            label: "Publish repository".to_owned(),
            kind: QuickKind::Publish,
            why: None,
        }
    }

    /// `busy`: an action of this checkout is running.
    #[must_use]
    pub fn of(status: Option<&Status>, busy: bool) -> Self {
        if busy {
            return Self::hint("Commit", BUSY);
        }
        let Some(status) = status else {
            return Self::hint("Commit", "Git status is unavailable.");
        };
        let term = status.term();
        let remote = status.has_primary_remote;
        let on_default = status.is_default_ref;
        let ahead = status.ahead > 0;
        let behind = status.behind > 0;
        let past_default = status.ahead_of_default.unwrap_or(status.ahead) > 0;
        if status.ref_name.is_none() {
            let why = format!(
                "Create and checkout a ref before pushing or opening a {}.",
                term.long()
            );
            return Self::hint("Commit", why);
        }
        if status.has_changes {
            return if behind || !remote {
                Self::run("Commit", Stacked::Commit)
            } else if status.open_request || on_default {
                Self::run("Commit & push", Stacked::CommitPush)
            } else {
                let label = format!("Commit, push & {}", term.short());
                Self::run(label, Stacked::CommitPushPr)
            };
        }
        let push = || {
            if status.open_request || on_default {
                Self::run("Push", Stacked::Push)
            } else {
                Self::run(format!("Push & create {}", term.short()), Stacked::CreatePr)
            }
        };
        if !status.has_upstream {
            return if !remote {
                Self::publish()
            } else if ahead {
                push()
            } else if status.open_request {
                Self::hint("Commit", UP_TO_DATE)
            } else {
                Self::hint("Push", "No local commits to push.")
            };
        }
        if ahead && behind {
            return Self::hint("Sync ref", DIVERGED);
        }
        if behind {
            return Self {
                label: "Pull".to_owned(),
                kind: QuickKind::Pull,
                why: None,
            };
        }
        if ahead {
            return if remote { push() } else { Self::publish() };
        }
        if !status.open_request && past_default && !on_default {
            return if remote {
                Self::run(format!("Create {}", term.short()), Stacked::CreatePr)
            } else {
                Self::publish()
            };
        }
        Self::hint("Commit", UP_TO_DATE)
    }
}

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
