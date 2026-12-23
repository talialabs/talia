//! The list by project folders: made-up data for its pictures and tests.

use std::sync::Arc;

use serde_json::{Value, json};
use talia_native_client::connection::State as Connection;
use talia_native_client::shell::ShellFold;
use talia_native_client::thread::RunStatus;
use talia_native_client::wire::ShellItem;

use crate::app::{App, Main, Server};
use crate::scenes::{Scene, answer, show, thread_of};

pub(crate) const ALL: &[(&str, Scene)] = &[
    ("folders", |app| listed(app, false)),
    ("folders-dark", |app| listed(app, true)),
    ("folders-two-lines", |app| two_lines(app, false)),
    ("folders-two-lines-dark", |app| two_lines(app, true)),
    ("folders-closed", |app| closed(app, false)),
    ("folders-closed-dark", |app| closed(app, true)),
    ("folders-dragged", |app| dragged(app, false)),
    ("folders-dragged-dark", |app| dragged(app, true)),
    ("folders-servers", |app| servers(app, false)),
    ("folders-servers-dark", |app| servers(app, true)),
    ("folders-menu", |app| menu(app, false)),
    ("folders-menu-dark", |app| menu(app, true)),
    ("folders-off", |app| threads_of(app, false)),
];

/// The id of the second server of the scene with two.
pub(crate) const ELSEWHERE: &str = "elsewhere";

pub(crate) fn thread(id: &str, project: &str, title: &str, sent: u8) -> Value {
    json!({
        "id": id, "projectId": project, "title": title,
        "modelSelection": {"instanceId": "claudeAgent", "model": "claude-opus-5-5"},
        "runtimeMode": "full-access", "branch": "feat/fog-signal",
        "status": "completed", "latestRunId": "r",
        "latestRunStartedAt": format!("2026-12-21T11:{sent:02}:00Z"),
        "latestRunCompletedAt": format!("2026-12-21T11:{sent:02}:30Z"),
        "latestUserMessageAt": format!("2026-12-21T11:{sent:02}:00Z"),
        "latestUserAuthoredMessageAt": format!("2026-12-21T11:{sent:02}:00Z"),
        "lastVisitedAt": "2026-12-21T11:59:00Z",
        "createdAt": "2026-12-21T09:00:00Z",
        "updatedAt": format!("2026-12-21T11:{sent:02}:30Z"),
    })
}

/// Lighthouse has more than a folder shows; Harbour has one that asks; the buoys are archived.
fn threads() -> Vec<Value> {
    let mut all = vec![thread("t2", "p1", "Fog signal starts late", 50)];
    let lamps = [
        "Trim the lamp wick",
        "Count the berths",
        "Name the channel markers",
        "Redraw the depth contours",
        "Grease the lens ring",
        "Paint the gallery rail",
        "Order spare mantles",
    ];
    for (index, title) in (3..).zip(lamps) {
        let sent = 49 - index;
        all.push(thread(&format!("t{index}"), "p1", title, sent));
    }
    let mut pinned = thread("t1", "p2", "Dredge the north channel", 30);
    pinned["pinnedAt"] = json!("2026-12-21T10:00:00Z");
    all.push(pinned);
    let mut asks = thread("h1", "p2", "Renew the mooring lines", 20);
    asks["status"] = json!("waiting");
    asks["pendingRuntimeRequest"] = json!({"id": "q1", "kind": "command"});
    all.push(asks);
    all.push(thread("h2", "p2", "Log the night arrivals", 18));
    all.push(thread("b1", "p4", "Retire the old buoy", 10));
    let mut rests = thread("s1", "p1", "Old tide tables", 5);
    rests["settledOverride"] = json!("settled");
    all.push(rests);
    all
}

pub(crate) fn project(id: &str, title: &str, root: &str, made: u8) -> Value {
    json!({
        "id": id, "title": title, "workspaceRoot": root,
        "createdAt": format!("2026-12-{made:02}T08:00:00Z"),
        "updatedAt": format!("2026-12-{made:02}T08:00:00Z"),
    })
}

fn projects() -> Vec<Value> {
    let mut pinned = project("p3", "Tide gauge", "/work/tide-gauge", 3);
    pinned["pinnedAt"] = json!("2026-12-20T08:00:00Z");
    let mut archived = project("p4", "Buoys", "/work/buoys", 1);
    archived["archivedAt"] = json!("2026-12-20T08:00:00Z");
    vec![
        project("p1", "Lighthouse", "/work/lighthouse", 2),
        project("p2", "Harbour", "/work/harbour", 4),
        pinned,
        archived,
    ]
}

/// Puts these projects and threads into a screen.
pub(crate) fn fill(main: &mut Main, projects: Vec<Value>, threads: Vec<Value>) {
    let item = json!({"kind": "snapshot", "snapshot": {
        "schemaVersion": 1, "snapshotSequence": 1, "archivedThreads": [],
        "projects": projects, "threads": threads,
    }});
    let mut fold = ShellFold::default();
    let Ok(item) = serde_json::from_value::<ShellItem>(item) else {
        return;
    };
    fold.apply(item);
    main.view.shell = Arc::new(fold.view());
}

/// The list as it is without folders.
fn threads_of(app: &mut App, dark: bool) {
    let items = vec![answer("answer", "r1", "The signal starts on time now.")];
    show(app, dark, thread_of(items, &[("r1", RunStatus::Completed)]));
    let Some(main) = app.main_mut() else { return };
    fill(main, projects(), threads());
    main.open_thread("t2");
}

fn listed(app: &mut App, dark: bool) {
    threads_of(app, dark);
    if let Some(main) = app.main_mut() {
        main.keep_preference("boringSidebarEnabled", json!(true));
    }
}

fn two_lines(app: &mut App, dark: bool) {
    listed(app, dark);
    if let Some(main) = app.main_mut() {
        main.keep_preference("boringSidebarMultilineRows", json!(true));
    }
}

/// The key of the folder of a project of the shown server.
fn key(app: &App, root: &str) -> String {
    format!("{}:{root}", app.shown_server())
}

/// Lighthouse and Harbour closed: the one that is open stays listed, the other says what waits.
fn closed(app: &mut App, dark: bool) {
    listed(app, dark);
    let lighthouse = key(app, "/work/lighthouse");
    let harbour = key(app, "/work/harbour");
    app.toggle_folder(&lighthouse);
    app.toggle_folder(&harbour);
}

/// Ordered by hand, Harbour lifted over Lighthouse.
fn dragged(app: &mut App, dark: bool) {
    listed(app, dark);
    if let Some(main) = app.main_mut() {
        main.keep_preference("sidebarProjectSortOrder", json!("manual"));
    }
    let lighthouse = key(app, "/work/lighthouse");
    let harbour = key(app, "/work/harbour");
    app.lift_folder(&harbour);
    app.folder_over(Some(&lighthouse));
}

/// The menu of Lighthouse's folder.
fn menu(app: &mut App, dark: bool) {
    listed(app, dark);
    let lighthouse = key(app, "/work/lighthouse");
    app.open_folder_menu(&lighthouse, rune::PointerPress { x: 130.0, y: 240.0 });
}

/// A second server, whose Lighthouse is a folder of its own and whose kelp farm is new.
fn servers(app: &mut App, dark: bool) {
    listed(app, dark);
    let mut other = Box::new(Main::new(Server::Scripted(Vec::new())));
    other.environment = "Build box".into();
    other.view.connection = Connection::Connected { failures: 0 };
    let farm = vec![
        project("k1", "Kelp farm", "/srv/kelp", 5),
        project("k2", "Lighthouse", "/srv/lighthouse", 2),
    ];
    let work = vec![
        thread("k9", "k1", "Measure the frond growth", 55),
        thread("k8", "k2", "Wire the second lamp", 12),
    ];
    fill(&mut other, farm, work);
    app.machines.hold_screen(ELSEWHERE, other);
}
