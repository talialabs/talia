//! The short list of threads with a row of every kind: made-up data for its pictures.

use std::sync::Arc;

use rune::{Mods, PointerPress};
use serde_json::json;
use talia_native_client::connection::State as Connection;
use talia_native_client::shell::{Section, ShellFold};
use talia_native_client::short_list::{CHOICE, SHORT};
use talia_native_client::thread::RunStatus;
use talia_native_client::thread_groups::{Group, Member, Part};
use talia_native_client::wire::ShellItem;

use crate::app::{App, Main, Server};
use crate::scenes::{Scene, answer, show, thread_of};
use crate::{glance_scenes, settings_scenes, tidy_view};

const ELSEWHERE: &str = "env-build";

pub(crate) const ALL: &[(&str, Scene)] = &[
    ("short-list", |app| listed(app, false)),
    ("short-list-dark", |app| listed(app, true)),
    ("short-list-picked", |app| picked(app, false)),
    ("short-list-picked-dark", |app| picked(app, true)),
    ("short-list-group-menu", |app| group_menu(app, false)),
    ("short-list-servers", |app| servers(app, false)),
];

/// Every section open: a pinned thread, one of every state, a group of two, drafts, and threads
/// that sleep and are settled.
pub(crate) fn listed(app: &mut App, dark: bool) {
    let items = vec![answer("answer", "r1", "The almanac is current.")];
    show(app, dark, thread_of(items, &[("r1", RunStatus::Completed)]));
    let Some(main) = app.main_mut() else { return };
    let mut config = settings_scenes::config(46);
    config["settings"]["threadGroupsEnabled"] = json!(true);
    main.set_config(&config);
    let mut threads = glance_scenes::threads();
    let titles = [
        ("t20", "Trim the lamp wick"),
        ("t21", "Ask about the night bell"),
        ("t22", "Old tide tables"),
        ("t23", "Older tide tables"),
    ];
    for (index, (id, title)) in titles.into_iter().enumerate() {
        let mut thread = json!({
            "id": id, "projectId": "p1", "title": title,
            "modelSelection": {"instanceId": "claudeAgent", "model": "claude-opus-5-5"},
            "runtimeMode": "full-access", "branch": "feat/fog-signal",
            "status": "completed", "latestRunId": "r",
            "latestRunStartedAt": "2026-12-21T10:40:00Z",
            "latestRunCompletedAt": "2026-12-21T10:50:00Z",
            "lastVisitedAt": "2026-12-21T11:55:00Z",
            "createdAt": format!("2026-12-21T08:{:02}:00Z", 50 - index),
            "updatedAt": "2026-12-21T10:50:00Z",
        });
        match id {
            "t20" => thread["pinnedAt"] = json!("2026-12-21T10:00:00Z"),
            "t21" => {
                thread["snoozedAt"] = json!("2026-12-21T11:00:00Z");
                thread["snoozedUntil"] = json!("2026-12-22T09:00:00Z");
            }
            _ => thread["settledOverride"] = json!("settled"),
        }
        threads.push(thread);
    }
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
    let mut shell = fold.view();
    for row in &mut shell.threads {
        if row.id == "t7" || row.id == "t8" {
            Arc::make_mut(row).group = Some(Arc::new(Member::sample("g-lamps", "Lamps")));
        }
    }
    main.view.shell = Arc::new(shell);
    main.new_thread_in("p1");
    main.set_draft_words("Paint the lantern room before the inspection");
    main.open_thread("t12");
    main.keep_preference(CHOICE, SHORT.into());
    main.turn_low_in_short(Section::Snoozed);
    main.turn_low_in_short(Section::Settled);
}

/// Rows of several sections selected, and their menu.
fn picked(app: &mut App, dark: bool) {
    listed(app, dark);
    let now = app.now;
    let one = Mods {
        cmd: true,
        ..Mods::default()
    };
    let server = app.shown_server().to_owned();
    for thread in ["t10", "t20"] {
        tidy_view::pressed(app, &server, thread, one);
    }
    let Some(main) = app.main_mut() else { return };
    main.open_row_menu("t10", PointerPress { x: 180.0, y: 190.0 }, now);
}

fn group_menu(app: &mut App, dark: bool) {
    listed(app, dark);
    let group = Group {
        id: "g-lamps".to_owned(),
        name: "Lamps".to_owned(),
        icon: None,
    };
    app.set_group_menu(Some((Part::Active, group)));
}

/// A second server, one of whose threads has the id of one of the first.
fn servers(app: &mut App, dark: bool) {
    listed(app, dark);
    // The shown server is this computer's own: its rows name no machine.
    app.show_as_own();
    let mut other = Box::new(Main::new(Server::Scripted(Vec::new())));
    other.environment = "Build box".into();
    other.quotes.environment = ELSEWHERE.into();
    other.view.connection = Connection::Connected { failures: 0 };
    let threads: Vec<_> = [("t10", "Wire the second lamp"), ("k1", "Oil the gate")]
        .map(|(id, title)| {
            json!({
                "id": id, "projectId": "k", "title": title,
                "modelSelection": {"instanceId": "claudeAgent", "model": "claude-opus-5-5"},
                "runtimeMode": "full-access", "status": "completed", "latestRunId": "r",
                "latestRunStartedAt": "2026-12-21T10:40:00Z",
                "latestRunCompletedAt": "2026-12-21T10:50:00Z",
                "lastVisitedAt": "2026-12-21T11:55:00Z",
                "createdAt": "2026-12-21T07:00:00Z", "updatedAt": "2026-12-21T10:50:00Z",
            })
        })
        .into();
    let item = json!({"kind": "snapshot", "snapshot": {
        "schemaVersion": 1, "snapshotSequence": 1, "archivedThreads": [],
        "projects": [{"id": "k", "title": "Gatehouse", "workspaceRoot": "/srv/gatehouse"}],
        "threads": threads,
    }});
    let mut fold = ShellFold::default();
    let Ok(item) = serde_json::from_value::<ShellItem>(item) else {
        return;
    };
    fold.apply(item);
    other.view.shell = Arc::new(fold.view());
    app.machines.hold_screen(ELSEWHERE, other);
}
