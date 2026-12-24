//! Tidying the thread list: selecting several, ordering by hand, undo, its width, the filter by machine: made-up data for its pictures.

use std::sync::Arc;

use rune::{Mods, PointerPress};
use serde_json::{Value, json};
use talia_native_client::shell::ShellFold;
use talia_native_client::thread::RunStatus;
use talia_native_client::wire::ShellItem;

use crate::app::App;
use crate::scenes::{Scene, answer, show, thread_of};
use crate::tidy_view;

pub(crate) const ALL: &[(&str, Scene)] = &[
    ("several", |app| listed(app, false)),
    ("several-dark", |app| listed(app, true)),
    ("several-picked", |app| picked(app, false)),
    ("several-picked-dark", |app| picked(app, true)),
    // More settled threads than the shelf shows at once.
    ("several-old", |app| old(app)),
    // Changes that wait for their server to be there again.
    ("several-waiting", |app| waiting(app)),
    // Folders held over the list, and the pointer at the list's edge.
    ("list-folder-over", |app| held_over(app, false)),
    ("list-folder-over-dark", |app| held_over(app, true)),
];

/// The list from the top: one pinned, four that rest, one settled. The second of them is open.
fn threads() -> Vec<Value> {
    let titles = [
        "Trim the lamp wick",
        "Fog signal starts late",
        "Count the berths",
        "Name the channel markers",
        "Redraw the depth contours",
        "Old tide tables",
    ];
    { titles.iter().enumerate() }
        .map(|(index, title)| {
            let mut thread = json!({
                "id": format!("t{}", index + 1), "projectId": "p1", "title": title,
                "modelSelection": {"instanceId": "claudeAgent", "model": "claude-opus-5-5"},
                "runtimeMode": "full-access", "branch": "feat/fog-signal",
                "status": "completed", "latestRunId": "r",
                "latestRunStartedAt": "2026-12-21T11:40:00Z",
                "latestRunCompletedAt": "2026-12-21T11:50:00Z",
                "lastVisitedAt": "2026-12-21T11:55:00Z",
                "createdAt": format!("2026-12-21T09:{:02}:00Z", 50 - index),
                "updatedAt": "2026-12-21T11:50:00Z",
            });
            match index {
                0 => thread["pinnedAt"] = json!("2026-12-21T10:00:00Z"),
                5 => thread["settledOverride"] = json!("settled"),
                _ => {}
            }
            thread
        })
        .collect()
}

fn listed(app: &mut App, dark: bool) {
    with(app, dark, threads());
}

fn old(app: &mut App) {
    let mut all = threads();
    let settled = all.last().cloned().unwrap_or_default();
    all.extend((7..=40).map(|number| {
        let mut thread = settled.clone();
        thread["id"] = json!(format!("t{number}"));
        thread["title"] = json!(format!("Tide table {number}"));
        thread
    }));
    with(app, false, all);
}

fn with(app: &mut App, dark: bool, threads: Vec<Value>) {
    let items = vec![answer("answer", "r1", "The signal starts on time now.")];
    show(app, dark, thread_of(items, &[("r1", RunStatus::Completed)]));
    let Some(main) = app.main_mut() else { return };
    let item = json!({"kind": "snapshot", "snapshot": {
        "schemaVersion": 1, "snapshotSequence": 1, "archivedThreads": [],
        "projects": [{"id": "p1", "title": "Lighthouse", "workspaceRoot": "/work/lighthouse"}],
        "threads": threads,
    }});
    let mut fold = ShellFold::default();
    let Ok(item) = serde_json::from_value::<ShellItem>(item) else {
        return;
    };
    fold.apply(item);
    main.view.shell = Arc::new(fold.view());
    main.open_thread("t2");
}

fn waiting(app: &mut App) {
    listed(app, false);
    let Some(main) = app.main_mut() else { return };
    let shell = Arc::make_mut(&mut main.view.shell);
    for row in &mut shell.threads {
        if row.id == "t3" || row.id == "t4" {
            Arc::make_mut(row).pending = true;
        }
    }
}

fn held_over(app: &mut App, dark: bool) {
    listed(app, dark);
    let Some(main) = app.main_mut() else { return };
    main.hold_files_over_list(true);
    main.point_edge(true);
}

/// Three rows selected, and their menu.
fn picked(app: &mut App, dark: bool) {
    listed(app, dark);
    let now = app.now;
    let range = Mods {
        shift: true,
        ..Mods::default()
    };
    let server = app.shown_server().to_owned();
    tidy_view::pressed(app, &server, "t4", range);
    let Some(main) = app.main_mut() else { return };
    main.open_row_menu("t3", PointerPress { x: 180.0, y: 190.0 }, now);
}
