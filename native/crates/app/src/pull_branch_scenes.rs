//! A pull request behind its base whose checks still run, and one the host will merge by itself.

use serde_json::{Value, json};

use crate::app::App;
use crate::app::right::Surface;
use crate::pull_review_scenes;
use crate::scenes::Scene;

pub const ALL: &[(&str, Scene)] = &[
    ("pull-branch", |app| {
        pull_review_scenes::open(app, false, &behind());
    }),
    ("pull-branch-dark", |app| {
        pull_review_scenes::open(app, true, &behind());
    }),
    ("pull-armed", |app| {
        pull_review_scenes::open(app, false, &armed());
    }),
    ("pull-armed-dark", |app| {
        pull_review_scenes::open(app, true, &armed());
    }),
];

/// Two servers side by side, each with this pull request in a tab of its thread.
pub fn on_two_servers(app: &mut App, detail: &Value) {
    let tools = |app: &mut App| crate::scenes::tools(app, false);
    crate::beside_scenes::both(app, tools, |main| {
        main.open_surface(Surface::PullRequest {
            project: Some("p1".into()),
            host: Some("github.com".into()),
            repository: "Harbour/Lighthouse".into(),
            number: 44,
        });
        crate::scenes::answer_pull(main, detail, &pull_review_scenes::talk_activity());
    });
}

/// Three commits behind, with a check still running.
#[must_use]
pub fn behind() -> Value {
    let mut detail = pull_review_scenes::talk_detail();
    let actions = json!([
        "merge",
        "close",
        "update-branch",
        "enable-auto-merge",
        "disable-auto-merge"
    ]);
    for who in ["capabilities", "viewerPermissions"] {
        detail[who]["actions"] = actions.clone();
        detail[who]["updateMethods"] = json!(["merge", "rebase"]);
    }
    detail["mergeability"] = "mergeable".into();
    detail["baseComparison"] = "behind".into();
    detail["behindBy"] = 3.into();
    detail["autoMergeEnabled"] = false.into();
    detail["checks"] = json!([{"name": "test", "status": "pending"}]);
    detail
}

/// Auto-merge is on.
#[must_use]
pub fn armed() -> Value {
    let mut detail = behind();
    detail["autoMergeEnabled"] = true.into();
    detail["autoMergeMethod"] = "squash".into();
    detail
}
