//! A thread's pull request with something to do about it, for pictures and tests.

use std::sync::Arc;

use serde_json::{Value, json};
use talia_native_client::issues::Link;

use crate::app::App;
use crate::{scenes, thread_pulls_scenes};

/// What the host says of the card's pull request.
#[must_use]
pub fn detail(draft: bool, mergeability: &str) -> Value {
    json!({
        "title": "Start the horn on time", "number": 52, "body": "The horn starts late.",
        "url": "https://github.com/harbour/lighthouse/pull/52",
        "author": {"login": "keeper"}, "state": "open", "isDraft": draft,
        "mergeability": mergeability, "additions": 84, "deletions": 12, "changedFiles": 3,
        "updatedAt": "2026-12-21T11:00:00.000Z",
        "headBranch": "horn/start", "headSha": "4f1c2ab", "baseBranch": "horn/clock",
        "checks": [{"name": "build", "status": "success"},
            {"name": "test", "status": "failure", "description": "2 failed"}],
        "capabilities": {"actions": ["merge", "ready"], "mergeMethods": ["merge"]},
        "viewerPermissions": {"actions": ["merge", "ready"]},
        "mergeCapabilities": {"merge": true}
    })
}

fn shown(app: &mut App, dark: bool, draft: bool, mergeability: &str) {
    thread_pulls_scenes::linked(app, dark);
    let Some(main) = app.main_mut() else { return };
    main.load_card_pull();
    let none = json!({"comments": [], "reviewThreads": []});
    scenes::answer_pull(main, &detail(draft, mergeability), &none);
}

/// Red checks: the card offers "Fix".
pub(crate) fn fix(app: &mut App, dark: bool) {
    shown(app, dark, false, "mergeable");
}

/// A draft: "Ready".
pub(crate) fn ready(app: &mut App, dark: bool) {
    shown(app, dark, true, "mergeable");
}

/// Conflicts: "Resolve".
pub(crate) fn resolve(app: &mut App, dark: bool) {
    shown(app, dark, false, "conflicting");
}

/// The menu of a watched row in the panel.
pub(crate) fn watch(app: &mut App, dark: bool) {
    thread_pulls_scenes::panel(app, dark);
    let Some(main) = app.main_mut() else { return };
    let mut config = main.server_config().value().clone();
    config["environment"]["capabilities"]["threadPullRequestWatch"] = json!(true);
    main.set_config(&config);
    main.toggle_linked_menu("github.com/harbour/lighthouse#52");
}

/// The dialog once the host said what its link names.
pub(crate) fn preview(app: &mut App, dark: bool) {
    thread_pulls_scenes::dialog(app, dark);
    let now = app.time();
    let Some(main) = app.main_mut() else { return };
    main.preview_tick(now);
    main.preview_tick(now + 400);
    let none = json!({"comments": [], "reviewThreads": []});
    scenes::answer_pull(main, &detail(false, "mergeable"), &none);
}

/// The panel with an issue above the pull requests.
pub(crate) fn issues(app: &mut App, dark: bool) {
    thread_pulls_scenes::panel(app, dark);
    let Some(main) = app.main_mut() else { return };
    let link: Option<Link> = serde_json::from_value(json!({
        "tracker": "github", "host": "github.com", "scope": "harbour/lighthouse", "key": "31",
        "projectId": "p1",
        "url": "https://github.com/harbour/lighthouse/issues/31", "displayKey": "#31",
        "title": "The horn is late after a power cut", "linkedAt": "2026-12-20T08:00:00.000Z",
    }))
    .ok();
    let open = main.thread_id().map(str::to_owned);
    for row in &mut Arc::make_mut(&mut main.view.shell).threads {
        if Some(&row.id) == open.as_ref() {
            Arc::make_mut(row).issues = Arc::new(link.clone().into_iter().collect());
        }
    }
}
