//! Made-up linked pull requests, for pictures and tests.

use std::sync::Arc;

use serde_json::{Value, json};
use talia_native_client::commits::pulls;
use talia_native_client::thread_pulls::Link;

use crate::app::App;
use crate::scenes;

fn link(number: u64, title: &str, source: &str, at: &str, snapshot: &Value) -> Value {
    let mut snapshot = snapshot.clone();
    snapshot["title"] = title.into();
    snapshot["syncedAt"] = "2026-12-21T11:55:00.000Z".into();
    snapshot["updatedAt"] = at.into();
    json!({
        "host": "github.com", "repository": "harbour/lighthouse", "number": number,
        "url": format!("https://github.com/harbour/lighthouse/pull/{number}"),
        "source": source, "linkedAt": at, "snapshot": snapshot, "stack": null,
    })
}

/// A stack of two of the host's own, one open beside it and one that was merged.
fn links() -> Vec<Link> {
    let layer = |number: u64, title: &str, head: &str, base: &str, checks: &str| {
        let mut found = link(
            number,
            title,
            "created",
            "2026-12-21T10:00:00.000Z",
            &json!({"state": "open", "headBranch": head, "baseBranch": base, "checksState": checks,
                    "author": {"login": "keeper"}, "additions": 84, "deletions": 12}),
        );
        found["stack"] = json!({"kind": "native", "id": "s1", "number": 1,
            "url": "https://github.com/harbour/lighthouse/stacks/1", "base": "main",
            "layers": [{"number": 51}, {"number": 52}]});
        found
    };
    let mut first = layer(
        51,
        "Read the fog horn's clock",
        "horn/clock",
        "main",
        "passing",
    );
    first["snapshot"]["reviewDecision"] = "approved".into();
    let mut second = layer(
        52,
        "Start the horn on time",
        "horn/start",
        "horn/clock",
        "failing",
    );
    second["watch"] = json!({"startedAt": "2026-12-21T10:30:00.000Z"});
    let tides = link(
        47,
        "Tide tables are one day off in leap years",
        "manual",
        "2026-12-21T08:00:00.000Z",
        &json!({"state": "open", "isDraft": true, "headBranch": "tides", "baseBranch": "main",
                "author": {"login": "pilot"}, "additions": 6, "deletions": 6}),
    );
    let buoys = link(
        39,
        "Say which buoy stopped answering",
        "agent",
        "2026-12-20T08:00:00.000Z",
        &json!({"state": "merged", "headBranch": "buoys", "baseBranch": "main"}),
    );
    [first, second, tides, buoys]
        .into_iter()
        .filter_map(|one| serde_json::from_value(one).ok())
        .collect()
}

/// The open thread with its links, as the shell would bring them.
pub(crate) fn linked(app: &mut App, dark: bool) {
    scenes::tools(app, dark);
    let Some(main) = app.main_mut() else { return };
    let open = main.thread_id().map(str::to_owned);
    let links = links();
    let shell = Arc::make_mut(&mut main.view.shell);
    for row in &mut shell.threads {
        if Some(&row.id) == open.as_ref() {
            let found: Vec<pulls::Link> = links.iter().map(Into::into).collect();
            let row = Arc::make_mut(row);
            row.pull = pulls::of_thread(&found, None, None);
            row.pulls = Arc::new(links.clone());
        }
    }
    let identity = serde_json::from_value(json!({
        "canonicalKey": "github.com/harbour/lighthouse", "provider": "github",
        "locator": {"remoteUrl": "git@github.com:harbour/lighthouse.git"},
        "displayName": "harbour/lighthouse",
    }))
    .ok();
    for project in &mut shell.projects {
        Arc::make_mut(project)
            .repository_identity
            .clone_from(&identity);
    }
}

/// The panel's list.
pub(crate) fn panel(app: &mut App, dark: bool) {
    linked(app, dark);
    if let Some(main) = app.main_mut() {
        main.open_pulls();
    }
}

/// The details card with all of them shown.
pub(crate) fn card(app: &mut App, dark: bool) {
    linked(app, dark);
    if let Some(main) = app.main_mut() {
        main.toggle_pulls_expanded();
    }
}

/// Linking one by its number.
pub(crate) fn dialog(app: &mut App, dark: bool) {
    panel(app, dark);
    let Some(main) = app.main_mut() else { return };
    main.open_link_dialog();
    if let Some(dialog) = &mut main.thread_pulls.dialog {
        dialog.reference.replace_text("#63".to_owned());
    }
}
