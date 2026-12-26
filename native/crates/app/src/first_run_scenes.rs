//! The first start: a server on this computer, agents, projects: made-up data for its pictures.

use serde_json::{Value, json};
use talia_native_client::first_run::welcome as rules;

use crate::app::App;
use crate::app::first_run::{Scanned, Welcome};
use crate::scenes::Scene;
use crate::settings_scenes;

pub(crate) const ALL: &[(&str, Scene)] = &[("welcome", agents), ("welcome-projects", projects)];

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
