//! The first start: a server on this computer, agents, projects: made-up data for its pictures.

use serde_json::{Value, json};
use talia_native_client::connect::SignIn;
use talia_native_client::first_run::sessions::{Came, Skipped};
use talia_native_client::first_run::welcome as rules;

use crate::app::App;
use crate::app::first_run::{Scanned, Welcome};
use crate::app::welcome_pages::Place;
use crate::scenes::Scene;
use crate::settings_scenes;

pub(crate) const ALL: &[(&str, Scene)] = &[
    ("welcome", agents),
    ("welcome-projects", projects),
    ("welcome-other-app", other_app),
    ("welcome-other-app-no-agent", other_app_without_agent),
    ("import-sessions", sessions),
    ("import-sessions-result", sessions_result),
];

/// One agent ready, one signed out, one not there and one turned off.
fn config() -> Value {
    let provider = |driver: &str, name: &str, more: Value| {
        let mut one = json!({"instanceId": driver, "driver": driver, "displayName": name,
            "enabled": true, "installed": true, "status": "ready",
            "auth": {"status": "authenticated"}, "models": []});
        for (key, value) in more.as_object().into_iter().flatten() {
            one[key] = value.clone();
        }
        one
    };
    let mut config = settings_scenes::config(46);
    config["providers"] = json!([
        provider("claudeAgent", "Claude", json!({})),
        provider(
            "codex",
            "Codex",
            json!({"status": "error", "auth": {"status": "unauthenticated"},
            "setup": {"canAuthenticate": true}})
        ),
        provider(
            "antigravity",
            "Antigravity",
            json!({"installed": false, "status": "error",
            "setup": {"canAuthenticate": true, "canInstall": true}})
        ),
        provider("pi", "Pi", json!({"enabled": false, "status": "disabled"})),
    ]);
    config
}

pub(crate) fn shown(app: &mut App, welcome: Welcome) {
    // A shown server, which the other scenes make.
    settings_scenes::limits(app, true, 46);
    if let Some(main) = app.main_mut() {
        main.set_config(&config());
        main.first_run.welcome = Some(welcome);
    }
}

fn agents(app: &mut App) {
    shown(app, Welcome::default());
}

fn projects(app: &mut App) {
    let folder = |path: &str, threads: u64, git: Value| {
        json!({"path": path, "title": path.rsplit('/').next(), "sources": ["claudeAgent"],
            "threadCount": threads, "lastActiveAt": null, "git": git})
    };
    let harbour = json!({"remoteKey": "example.com/harbour", "repository": "example/harbour"});
    let mut welcome = Welcome::default();
    welcome.all = true;
    welcome.scan = Scanned::Found(rules::scan(&json!({"candidates": [
        folder("/home/keeper/harbour", 12, harbour.clone()),
        folder("/home/keeper/harbour-review", 2, harbour),
        folder("/home/keeper/notes", 4, Value::Null),
    ]})));
    shown(app, welcome);
}

/// The history of four folders, session by session, opened from the settings.
fn history() -> Value {
    let session = |id: &str, source: &str, title: &str, first: &str, at: &str, state: &str| {
        json!({"id": id, "source": source, "providerInstanceId": source, "title": title,
            "firstMessage": first, "lastActiveAt": at, "bytes": 20_000, "state": state})
    };
    let (claude, codex) = ("claudeAgent", "codex");
    let folder = |name: &str, git: Value, sessions: Value| {
        json!({"path": format!("/home/keeper/{name}"), "title": name, "projectId": null,
            "git": git, "sessions": sessions})
    };
    let harbour = json!({"remoteKey": "example.com/harbour", "repository": "example/harbour"});
    json!({
        "projects": [
            folder("harbour", harbour, json!([
                session("1", claude, "Repaint the harbour crane",
                    "The crane at pier four is rusty. Which paint holds against salt?",
                    "2026-12-21T07:10:00Z", "new"),
                session("2", codex, "Count the buoys", "Count the buoys",
                    "2026-12-20T16:00:00Z", "new"),
                session("3", claude, "Tide table for the spring",
                    "Make a table of the tides from March to May.",
                    "2026-12-18T09:30:00Z", "changed"),
                session("4", claude, "Night watch plan",
                    "Two people for each night, nobody twice in a row.",
                    "2026-12-16T21:00:00Z", "here"),
                session("5", codex, "Lamp of the lighthouse",
                    "The lamp turns too slowly since the storm.",
                    "2026-12-09T12:00:00Z", "elsewhere"),
                session("6", claude, "Winter storage of the boats",
                    "Where do the boats go in winter?", "2026-08-02T12:00:00Z", "new"),
            ])),
            folder("notes", Value::Null, json!([
                session("7", claude, "Letter to the ferry company",
                    "Write a letter that asks for the summer timetable.",
                    "2026-12-14T12:00:00Z", "new"),
                session("8", codex, "Shopping for the galley", "Shopping for the galley",
                    "2026-03-02T12:00:00Z", "deleted"),
            ])),
        ],
        "folderGone": 14, "noProject": 3, "truncated": false,
        "scannedAt": "2026-12-21T12:00:00Z",
    })
}

fn listed(app: &mut App) {
    listed_of(app, &history());
}

/// The sessions of this history, to choose from.
pub(crate) fn listed_of(app: &mut App, history: &Value) {
    let mut welcome = Welcome::default();
    welcome.review = true;
    shown(app, welcome);
    if let Some(main) = app.main_mut() {
        main.sessions_listed(history);
    }
}

/// Beside a T3 Code, which some of the sessions are of.
fn sessions(app: &mut App) {
    listed(app);
    let mut config = config();
    config["providers"][0]["models"] =
        json!([{"slug": "claude-sonnet-5-5", "name": "Claude Sonnet 5.5"}]);
    config["environment"]["capabilities"]["appImport"] = json!(true);
    config["environment"]["capabilities"]["appImportKeys"] = json!(true);
    if let Some(main) = app.main_mut() {
        main.set_config(&config);
    }
}

fn other_app(app: &mut App) {
    sessions(app);
    app.connect.shows(SignIn::Out { why: None });
    let main = app.main_mut();
    if let Some(welcome) = main.and_then(|main| main.first_run.welcome.as_mut()) {
        (welcome.review, welcome.place) = (false, Place::OtherApp);
    }
}

fn other_app_without_agent(app: &mut App) {
    other_app(app);
    if let Some(main) = app.main_mut() {
        let mut config = main.server_config().value().clone();
        config["providers"][0]["status"] = json!("error");
        main.set_config(&config);
    }
}

fn sessions_result(app: &mut App) {
    listed(app);
    let skipped = |title: &str, why: &str| Skipped {
        title: title.into(),
        why: why.into(),
    };
    let came = Came {
        asked: 46,
        imported: 42,
        continued: 1,
        here: 1,
        skipped: vec![
            skipped("Lamp of the lighthouse", "Its file cannot be read."),
            skipped(
                "Tide table for the spring",
                "Its thread went on in talia, so what was added elsewhere cannot be put into it.",
            ),
        ],
        unanswered: 0,
    };
    let main = app.main_mut();
    if let Some(welcome) = main.and_then(|main| main.first_run.welcome.as_mut()) {
        welcome.listing.result = Some(came);
    }
}
