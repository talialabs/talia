//! A pull request whose runs passed, failed and wait, with verdicts of several reviewers, and
//! the rows at the top of its page unfolded.

use serde_json::{Value, json};

use crate::app::App;
use crate::app::pull_checks::Part;
use crate::pull_review_scenes;
use crate::scenes::Scene;

pub const ALL: &[(&str, Scene)] = &[
    ("pull-checks-rows", |app| open(app, false, &detail(), &[])),
    ("pull-checks-runs", |app| {
        open(app, false, &detail(), &[Part::Checks, Part::Reviews]);
    }),
    ("pull-checks-methods", |app| {
        open(app, false, &detail(), &[]);
        if let Some(main) = app.main_mut()
            && let Some(page) = main.pull_key()
        {
            main.toggle_pull_methods(&page);
        }
    }),
    ("pull-checks-runs-dark", |app| {
        open(app, true, &detail(), &[Part::Checks, Part::Reviews]);
    }),
];

const RUNS: &str = "https://example.invalid/keeper/lighthouse/actions/runs";

/// Runs of every kind, two asked to review and one who did unasked.
#[must_use]
pub fn detail() -> Value {
    let mut detail = pull_review_scenes::talk_detail();
    detail["mergeability"] = "mergeable".into();
    let actions = json!(["merge", "close", "approve-workflows"]);
    for who in ["capabilities", "viewerPermissions"] {
        detail[who]["actions"] = actions.clone();
    }
    detail["capabilities"]["reviewers"] = json!({"request": true, "listCandidates": true});
    detail["viewerPermissions"]["requestReviewers"] = true.into();
    detail["reviewers"] = json!([{"login": "mira"}, {"login": "oskar"}]);
    detail["workflowApprovalsRequired"] = 1.into();
    let run = |name: &str, status: &str, seconds: u64| {
        let url = format!("{RUNS}/{seconds}");
        let mut run = json!({"name": name, "status": status, "url": url});
        if seconds > 0 {
            run["startedAt"] = "2026-12-21T12:00:00Z".into();
            let (minutes, seconds) = (seconds / 60, seconds % 60);
            run["completedAt"] = format!("2026-12-21T12:{minutes:02}:{seconds:02}Z").into();
        }
        run
    };
    detail["checks"] = json!([
        run("build", "success", 252),
        run(
            "unit tests (linux, with the slow ones and the ones that need a lamp)",
            "failure",
            41
        ),
        run("lint", "skipped", 2),
        run("deploy preview", "action-required", 0),
        run("end to end", "pending", 0),
    ]);
    detail
}

/// One approval before the newest commit, one request for changes, one approval that stands.
#[must_use]
pub fn activity() -> Value {
    let mut activity = pull_review_scenes::talk_activity();
    let verdict = |id: &str, by: &str, state: &str, at: &str| {
        json!({"id": id, "kind": "review", "author": {"login": by}, "body": "",
            "reviewState": state, "createdAt": at})
    };
    if let Some(comments) = activity["comments"].as_array_mut() {
        comments.extend([
            verdict("r1", "oskar", "APPROVED", "2026-12-21T09:00:00Z"),
            verdict("r2", "mira", "CHANGES_REQUESTED", "2026-12-21T13:00:00Z"),
            verdict("r3", "ada", "APPROVED", "2026-12-21T14:00:00Z"),
        ]);
    }
    activity["commits"] = json!([
        {"oid": "a1", "messageHeadline": "Light the lamp",
            "committedDate": "2026-12-21T08:00:00Z"},
        {"oid": "a2", "messageHeadline": "Trim the wick",
            "committedDate": "2026-12-21T10:00:00Z"},
    ]);
    activity
}

/// The page of `detail` with these rows unfolded.
pub fn open(app: &mut App, dark: bool, detail: &Value, open: &[Part]) {
    pull_review_scenes::open_with(app, dark, detail, &activity());
    let Some(main) = app.main_mut() else { return };
    let Some(page) = main.pull_key() else { return };
    for part in open {
        main.toggle_pull_part(&page, *part);
    }
}
