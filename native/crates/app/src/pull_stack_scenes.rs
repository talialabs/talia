//! A pull request in the middle of a stack of three, and the question before all of it is merged.

use serde_json::{Value, json};

use crate::app::App;
use crate::app::right::Surface;
use crate::issues_scenes::answer;
use crate::pull_review_scenes::{self, talk_activity};
use crate::scenes::{self, Scene};

pub const ALL: &[(&str, Scene)] = &[
    ("pull-stack", |app| open(app, false)),
    ("pull-stack-dark", |app| open(app, true)),
    ("pull-stack-tab", beside),
];

/// `#44` of a host that merges stacks.
#[must_use]
pub fn detail() -> Value {
    let mut detail = pull_review_scenes::talk_detail();
    let actions = json!(["merge", "close", "enable-auto-merge", "disable-auto-merge"]);
    for who in ["capabilities", "viewerPermissions"] {
        detail[who]["actions"] = actions.clone();
    }
    detail["capabilities"]["stacks"] = true.into();
    detail["capabilities"]["stackActions"] = true.into();
    detail["capabilities"]["stackAutoMerge"] = true.into();
    detail["viewerPermissions"]["stackRebase"] = true.into();
    detail["autoMergeEnabled"] = false.into();
    detail
}

/// `#44` between one below and one above it.
#[must_use]
pub fn stack() -> Value {
    let layer = |number: u64, title: &str, head: &str| {
        json!({"number": number, "title": title, "isDraft": false, "headSha": head,
            "headBranch": format!("work/{number}"), "state": "open"})
    };
    json!({"id": "9", "number": 9, "url": "https://github.com/Harbour/Lighthouse/stacks/9",
    "base": "main", "layers": [
        layer(43, "Read the lamp's state from disk", "1a2b3c4"),
        layer(44, "Keep the lamp lit across restarts", "4f1c2ab"),
        layer(45, "Show since when it is lit", "9d8e7f6"),
    ]})
}

fn open(app: &mut App, dark: bool) {
    pull_review_scenes::open(app, dark, &detail());
    if let Some(main) = app.main_mut() {
        answer(main, "pullRequests.stack", Ok(stack()));
    }
}

/// The same page in a tab of the thread, where a press on a layer opens that one.
fn beside(app: &mut App) {
    scenes::tools(app, false);
    if let Some(main) = app.main_mut() {
        main.open_surface(Surface::PullRequest {
            project: Some("p1".into()),
            host: Some("github.com".into()),
            repository: "Harbour/Lighthouse".into(),
            number: 44,
        });
        scenes::answer_pull(main, &detail(), &talk_activity());
        answer(main, "pullRequests.stack", Ok(stack()));
    }
}
