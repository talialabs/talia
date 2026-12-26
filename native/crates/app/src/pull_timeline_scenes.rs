//! Made-up states of the Timeline tab of a pull request, for pictures and tests.

use serde_json::{Value, json};
use talia_native_client::time::millis;

use crate::app::App;
use crate::app::pull_code::Tab;
use crate::{pull_code_scenes, pulls_scenes, scenes};

pub const ALL: &[(&str, scenes::Scene)] = &[
    ("pull-timeline", |app| open(app, false)),
    ("pull-timeline-dark", |app| open(app, true)),
];

#[must_use]
pub fn detail() -> Value {
    let mut detail = pull_code_scenes::detail();
    detail["createdAt"] = "2026-12-19T08:00:00.000Z".into();
    detail
}

#[must_use]
pub fn activity() -> Value {
    let bea = json!({"login": "bea"});
    let cal = json!({"login": "cal"});
    let mut activity = pull_code_scenes::activity();
    activity["commits"][0]["authors"] = json!([cal]);
    activity["commits"][0]["checks"] = json!({"state": "passing", "passed": 4, "total": 4});
    activity["commits"][1]["authors"] = json!([cal]);
    activity["reviewRequests"] = json!([
        {"actor": cal, "reviewer": bea, "createdAt": "2026-12-20T11:00:00.000Z"},
    ]);
    activity["comments"] = json!([
        {"id": "r1", "kind": "review", "author": bea, "reviewState": "CHANGES_REQUESTED",
            "body": "The lamp **forgets** its state when the write fails.",
            "createdAt": "2026-12-20T15:00:00.000Z",
            "url": "https://github.com/Harbour/Lighthouse/pull/44#pullrequestreview-1"},
    ]);
    activity["reviewThreads"] = json!([
        {"id": "t1", "path": "src/lamp.ts", "line": 4, "side": "right", "isResolved": false,
            "comments": [{"id": "c1", "author": bea, "body": "What if this throws?",
                "createdAt": "2026-12-20T14:59:00.000Z"}]},
    ]);
    activity
}

/// The same with two comments one after the other, and what the commits changed.
#[must_use]
pub fn talked() -> Value {
    let mut activity = activity();
    activity["commentCount"] = 4.into();
    for (index, lines) in [(0, (18, 4)), (1, (6, 2))] {
        activity["commits"][index]["additions"] = lines.0.into();
        activity["commits"][index]["deletions"] = lines.1.into();
    }
    let said = |id: &str, by: &str, body: &str, at: &str| {
        json!({"id": id, "kind": "issue-comment", "author": {"login": by}, "body": body,
            "createdAt": at, "reactions": [{"content": "rocket", "count": 1, "actors": ["bea"],
                "viewerHasReacted": false}],
            "url": format!("https://github.com/Harbour/Lighthouse/pull/44#issuecomment-{id}")})
    };
    if let Some(comments) = activity["comments"].as_array_mut() {
        comments.push(said(
            "11",
            "cal",
            "Tried it at the pier.",
            "2026-12-20T11:30:00.000Z",
        ));
        comments.push(said("12", "dan", "Same here.", "2026-12-20T11:40:00.000Z"));
    }
    activity
}

/// The list with the first pull request beside it, on the Timeline tab.
pub fn open(app: &mut App, dark: bool) {
    pulls_scenes::page(app, dark);
    // Looked at between the first commit and the review, so the line of what is new is there.
    if let Some(url) = detail()["url"].as_str()
        && let Some(seen) = millis("2026-12-20T12:00:00.000Z")
    {
        app.looked_at_timeline(url, seen);
    }
    let Some(main) = app.main_mut() else { return };
    let groups = main.pulls.groups();
    let mut entries = groups.iter().flat_map(|group| &group.entries);
    let first = entries.find(|one| one.number == 44).cloned();
    let Some(first) = first else { return };
    main.select_pull(&first);
    let mut detail = detail();
    detail["capabilities"]["review"]["resolve"] = true.into();
    detail["viewerPermissions"]["resolve"] = true.into();
    detail["capabilities"]["reactions"] = true.into();
    detail["viewerPermissions"]["comment"] = true.into();
    scenes::answer_pull(main, &detail, &talked());
    main.choose_pull_tab(Tab::Timeline);
}
