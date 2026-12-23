//! What a row of the thread list says at a glance: made-up data for its pictures. The rows are
//! read from the wire, as a server would say them.

use std::sync::Arc;

use serde_json::{Value, json};
use talia_native_client::connection::State as Connection;
use talia_native_client::shell::ShellFold;
use talia_native_client::thread::RunStatus;
use talia_native_client::wire::ShellItem;

use crate::app::App;
use crate::scenes::{Scene, answer, show, thread_of};

pub(crate) const ALL: &[(&str, Scene)] = &[
    ("states", |app| states(app, false)),
    ("states-dark", |app| states(app, true)),
    ("states-offline", offline),
];

/// A thread for each word a row can say, under the titles that name them.
fn threads() -> Vec<Value> {
    let ran = |status: &str| {
        json!({
            "status": status, "latestRunId": "r", "latestRunStartedAt": "2026-12-21T11:56:00Z",
        })
    };
    let done = |status: &str| {
        let mut run = ran(status);
        run["latestRunCompletedAt"] = json!("2026-12-21T11:50:00Z");
        run
    };
    let seen = |mut thread: Value| {
        thread["lastVisitedAt"] = json!("2026-12-21T11:00:00Z");
        thread
    };
    let with = |mut thread: Value, field: &str, value: Value| {
        thread[field] = value;
        thread
    };
    let running = || with(ran("running"), "activeRunId", json!("r"));
    let request = |kind: &str| json!({"id": "q", "kind": kind});
    let task = |kind: &str, field: &str| json!([{"taskId": "t", "kind": kind, field: true}]);
    [
        (
            "Fog signal starts too late",
            with(
                running(),
                "pendingRuntimeRequest",
                request("command_approval"),
            ),
        ),
        (
            "Which chart is the newest one?",
            with(running(), "pendingRuntimeRequest", request("user_input")),
        ),
        (
            "Sign in to the tide service",
            with(
                done("completed"),
                "pendingBackgroundTasks",
                task("command", "needsUserAction"),
            ),
        ),
        (
            "A guest's note on the buoys",
            with(done("completed"), "pendingGuestMessageCount", json!(1)),
        ),
        (
            "Draw the harbour wall anew",
            with(done("failed"), "lastErrorClass", json!("usage_limit")),
        ),
        ("Import the old tide tables", seen(done("failed"))),
        ("Name the channel markers", seen(done("completed"))),
        ("Count the berths", seen(json!({"status": "idle"}))),
        ("Set up the survey boat", ran("preparing")),
        ("Redraw the depth contours", running()),
        (
            "Keep the almanac current",
            with(running(), "goal", json!({"status": "active"})),
        ),
        (
            "Wait for the night's soundings",
            with(
                done("completed"),
                "pendingBackgroundTasks",
                task("background_task", "awaited"),
            ),
        ),
    ]
    .into_iter()
    .enumerate()
    .map(|(index, (title, more))| {
        let mut thread = json!({
            "id": format!("t{}", index + 1), "projectId": "p1", "title": title,
            "modelSelection": {"instanceId": "claudeAgent", "model": "claude-opus-5-5"},
            "runtimeMode": "full-access", "branch": "feat/fog-signal",
            "createdAt": format!("2026-12-21T09:{:02}:00Z", 59 - index),
            "updatedAt": "2026-12-21T11:50:00Z",
        });
        if let (Some(thread), Value::Object(more)) = (thread.as_object_mut(), more) {
            thread.extend(more);
        }
        thread
    })
    .collect()
}

/// The list with those threads in it, and the last of them open, so that both shelves show.
fn states(app: &mut App, dark: bool) {
    let items = vec![answer("answer", "r1", "The almanac is current.")];
    show(app, dark, thread_of(items, &[("r1", RunStatus::Completed)]));
    let Some(main) = app.main_mut() else { return };
    let item = json!({"kind": "snapshot", "snapshot": {
        "schemaVersion": 1, "snapshotSequence": 1, "archivedThreads": [],
        "projects": [{"id": "p1", "title": "Lighthouse", "workspaceRoot": "/work/lighthouse"}],
        "threads": threads(),
    }});
    let mut fold = ShellFold::default();
    let Ok(item) = serde_json::from_value::<ShellItem>(item) else {
        return;
    };
    fold.apply(item);
    main.view.shell = Arc::new(fold.view());
    main.open_thread("t11");
}

/// The server cannot be reached: the rows of threads at work say so.
fn offline(app: &mut App) {
    states(app, false);
    if let Some(main) = app.main_mut() {
        main.view.connection = Connection::Blocked {
            reason: "The server cannot be reached.".to_owned(),
            pair_again: false,
        };
    }
}
