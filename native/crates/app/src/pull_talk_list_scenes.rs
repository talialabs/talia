//! A pull request with much said on it: a standing request for changes, open and resolved
//! threads, a bot, a dismissed review and more comments than are shown at first.

use serde_json::{Value, json};

use crate::app::App;
use crate::{pull_review_scenes, scenes};

pub const ALL: &[(&str, scenes::Scene)] = &[
    ("pull-conversation", |app| conversation(app, false)),
    ("pull-conversation-dark", |app| conversation(app, true)),
];

/// An address of a comment of the scene's pull request.
pub const LINK: &str = "https://github.com/Harbour/Lighthouse/pull/44#issuecomment-";

fn at(day: u32, hour: u32) -> String {
    format!("2026-12-{day:02}T{hour:02}:00:00.000Z")
}

#[must_use]
pub fn activity() -> Value {
    let mut comments: Vec<Value> = (1..=13)
        .map(|number| {
            json!({"id": format!("c{number}"), "kind": "issue-comment",
                "author": {"login": "oskar"}, "body": format!("Night {number}: still dark."),
                "url": format!("{LINK}{number}"), "createdAt": at(10, number)})
        })
        .collect();
    comments.extend([
        json!({"id": "v1", "kind": "review", "author": {"login": "mira"},
            "body": "The lamp must not go out while the disk is full.",
            "reviewState": "CHANGES_REQUESTED", "createdAt": at(20, 9)}),
        json!({"id": "v2", "kind": "review", "author": {"login": "ada"},
            "body": "Looked fine to me.", "reviewState": "DISMISSED",
            "createdAt": at(12, 9)}),
        json!({"id": "b1", "kind": "issue-comment",
            "author": {"login": "harbour-bot", "isBot": true},
            "body": "Coverage went down by 0.2%.", "createdAt": at(15, 9)}),
    ]);
    // As the host sends them: by when they were said.
    comments.sort_by_key(|one| one["createdAt"].as_str().map(str::to_owned));
    let thread = |id: &str, note: &str, who: &str, body: &str, resolved: bool, day: u32| {
        json!({"id": id, "path": "src/lamp.rs", "line": 18, "isResolved": resolved,
            "comments": [{"id": note, "author": {"login": who}, "body": body,
                "createdAt": at(day, 8)}]})
    };
    json!({
        "comments": comments,
        "commentsTruncated": true,
        "commits": [{"oid": "4f1c2ab", "messageHeadline": "Keep the lamp lit",
            "committedDate": at(9, 9)}],
        "reviewRequests": [{"actor": null, "reviewer": {"login": "mira"}, "createdAt": at(21, 9)}],
        "reviewThreads": [
            thread("t1", "n1", "mira", "What if the disk is full?", false, 19),
            thread("t2", "n2", "oskar", "Which clock is this?", false, 18),
            thread("t3", "n3", "mira", "Typo.", true, 17),
        ],
    })
}

fn conversation(app: &mut App, dark: bool) {
    let detail = pull_review_scenes::talk_detail();
    pull_review_scenes::open_with(app, dark, &detail, &activity());
}
