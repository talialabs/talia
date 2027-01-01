//! A pull request in the middle of a stack of three, and the question before all of it is merged.

use serde_json::{Value, json};
use talia_native_client::pull_stack::Act;

use crate::app::App;
use crate::app::pull_stack::Drawn;
use crate::app::right::Surface;
use crate::issues_scenes::answer;
use crate::pull_review_scenes::{self, talk_activity};
use crate::scenes::{self, Scene};

pub const ALL: &[(&str, Scene)] = &[
    ("pull-stack", |app| open(app, false)),
    ("pull-stack-dark", |app| open(app, true)),
    ("pull-stack-tab", beside),
    ("pull-stack-question", |app| asked(app, false)),
    ("pull-stack-question-dark", |app| asked(app, true)),
    ("pull-stack-question-changed", changed),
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

/// "Merge stack" was pressed.
fn asked(app: &mut App, dark: bool) {
    open(app, dark);
    let Some(main) = app.main_mut() else { return };
    let (Some(page), Some(stack)) = (main.pull_key(), main.pull_stack().cloned()) else {
        return;
    };
    let drawn = Drawn {
        page,
        stack,
        number: 44,
        method: main.merge_method().unwrap_or_default(),
    };
    main.ask_stack_action(&drawn, Act::Merge);
}

/// Somebody pushed to the layer below before the yes, and it is asked again.
fn changed(app: &mut App) {
    asked(app, false);
    let now = app.time();
    let Some(main) = app.main_mut() else { return };
    main.confirm_stack_action(now);
    let mut moved = stack();
    moved["layers"][0]["headSha"] = "7777777".into();
    // What was read after the yes, and then the page's own read.
    for _ in 0..2 {
        for (method, said) in [
            ("pullRequests.invalidate", Value::Null),
            ("pullRequests.detail", detail()),
            ("pullRequests.activity", talk_activity()),
            ("pullRequests.stack", moved.clone()),
        ] {
            answer(main, method, Ok(said));
        }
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
