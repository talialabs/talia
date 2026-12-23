//! A pull request's comments and threads: a long comment, reviews shut to a line, a thread with
//! replies of which the host left some out. And a long description with task boxes and pictures.

use serde_json::{Value, json};

use crate::app::App;
use crate::{pull_review_scenes, scenes};

pub const ALL: &[(&str, scenes::Scene)] = &[
    ("pull-comments", |app| page(app, false)),
    ("pull-comments-dark", |app| page(app, true)),
    ("pull-description", |app| described(app)),
];

#[must_use]
pub fn activity() -> Value {
    let long: String = (1..=30)
        .map(|line| format!("- step {line} of the night run\n"))
        .collect();
    json!({
        "comments": [
            {"id": "c1", "kind": "issue-comment", "author": {"login": "oskar"},
                "body": long, "createdAt": "2026-12-21T11:40:00.000Z",
                "url": "https://github.com/Harbour/Lighthouse/pull/44#issuecomment-1"},
            {"id": "r1", "kind": "review", "reviewState": "CHANGES_REQUESTED",
                "author": {"login": "mira"}, "body": "The **lamp** still flickers.",
                "createdAt": "2026-12-21T11:50:00.000Z"},
            {"id": "r2", "kind": "review", "reviewState": "APPROVED",
                "author": {"login": "oskar"}, "body": "",
                "createdAt": "2026-12-21T12:40:00.000Z"},
        ],
        "reviewThreads": [
            {"id": "t1", "path": "src/lamp.rs", "line": 18, "isResolved": false,
                "commentCount": 4, "comments": [
                {"id": "n1", "author": {"login": "mira"}, "body": "What if the disk is full?",
                    "createdAt": "2026-12-21T12:00:00.000Z",
                    "url": "https://github.com/Harbour/Lighthouse/pull/44#discussion_r1"},
                {"id": "n2", "author": {"login": "oskar"}, "body": "Then the lamp stays on.",
                    "createdAt": "2026-12-21T12:10:00.000Z"}]},
        ],
    })
}

fn page(app: &mut App, dark: bool) {
    let detail = pull_review_scenes::talk_detail();
    pull_review_scenes::open(app, dark, &detail);
    let Some(main) = app.main_mut() else { return };
    scenes::answer_pull(main, &detail, &activity());
}

/// A description that may be rewritten, too long to show whole.
#[must_use]
pub fn body() -> String {
    let steps: String = (1..=30).map(|line| format!("- night {line}\n")).collect();
    format!(
        "- [ ] trim the wick\n- [x] fill the oil\n\n![before](https://example.test/before.png) \
         ![after](https://example.test/after.png)\n\n{steps}"
    )
}

fn described(app: &mut App) {
    let mut detail = pull_review_scenes::talk_detail();
    detail["body"] = body().into();
    detail["capabilities"]["edit"] = json!({"changeRequest": true, "comment": true});
    detail["viewerPermissions"]["editChangeRequest"] = true.into();
    pull_review_scenes::open(app, false, &detail);
}
