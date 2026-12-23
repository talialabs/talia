//! A thread's pull request with something to do about it, for pictures and tests.

use serde_json::{Value, json};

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
