//! Settings, Reports: made-up data for its pictures.

use serde_json::{Value, json};
use talia_native_client::wire::ModelSelection;

use crate::app::App;
use crate::app::settings::Page;
use crate::scenes::Scene;
use crate::settings_scenes;

pub(crate) const ALL: &[(&str, Scene)] = &[
    ("settings-reports", |app| page(app, false)),
    ("settings-reports-dark", |app| open(app, true, "picture")),
    ("settings-reports-writer", |app| writer(app, false)),
    ("settings-reports-writer-dark", |app| writer(app, true)),
    ("settings-reports-waiting", |app| waiting(app)),
    ("settings-reports-open", |app| open(app, false, "picture")),
    ("settings-reports-held", |app| open(app, false, "name")),
];

/// What a server answers that keeps a report of each state.
#[must_use]
pub fn reports() -> Value {
    let body = "### Kind\n\nSomething is wrong\n\n### Where\n\nSomething else\n\n### Version\n\n\
        unknown, linux x86_64\n\n### What happens\n\n```text\nNow and then no picture comes for 20 \
        seconds.\n\nWhat should have happened:\nA picture, or it says at once that the page \
        crashed.\n```\n\n### How to see it\n\n```text\nNot known.\n```\n\n### Anything else\n\n\
        ```text\nKind: bug\nPlace: browser\n```";
    let report = |id: &str, minute: u8, actual: &str| {
        json!({"id": id, "createdAt": format!("2026-12-21T11:{minute:02}:00.000Z"), "seen": 1,
            "kind": "bug", "place": "browser", "actual": actual})
    };
    let mut picture = report(
        "picture",
        55,
        "Now and then no picture comes for 20 seconds.",
    );
    picture["seen"] = 3.into();
    picture["title"] = "browser: Now and then no picture comes for 20 seconds".into();
    picture["body"] = body.into();
    let mut name = report("name", 40, "The page of [redacted] stays white.");
    name["why"] = "Something in it is private to this machine or its user, or was taken out. Say \
        it anew without names, paths, addresses and keys."
        .into();
    let mut there = report("there", 30, "The list of files is empty after a restart.");
    there["sentAt"] = "2026-12-21T11:35:00.000Z".into();
    there["issue"] = "https://github.example/talialabs/talia/issues/7".into();
    let mut unclear = report("unclear", 20, "A stopped run is shown as running.");
    unclear["sentAt"] = "2026-12-21T11:25:00.000Z".into();
    json!({"repository": "talialabs/talia", "perDay": 5, "left": 3, "more": 0,
        "reports": [picture, name, there, unclear]})
}

/// A server with Claude, two that write from the words alone, and one that is not offered.
#[must_use]
pub fn writers() -> Value {
    let mut config = settings_scenes::config(41);
    let more = |id: &str, name: &str, model: &str, model_name: &str| {
        json!({"instanceId": id, "driver": id, "displayName": name, "enabled": true,
            "installed": true, "status": "ready", "auth": {"status": "authenticated"},
            "models": [{"slug": model, "name": model_name, "isDefault": true}]})
    };
    if let Some(all) = config["providers"].as_array_mut() {
        all.push(more("opencode", "OpenCode", "acme/swift", "Swift"));
        all.push(more("muse", "Muse", "muse-1", "Muse 1"));
    }
    config
}

/// Codex is chosen, by which a report is written from the words alone.
fn writer(app: &mut App, dark: bool) {
    page(app, dark);
    if let Some(main) = app.main_mut() {
        main.set_config(&writers());
        main.choose_report_writer(Some(&ModelSelection {
            instance_id: "codex".into(),
            model: "gpt-6-sol".into(),
            options: Vec::new(),
        }));
    }
}

/// The button is hidden, and a report waits for the person.
fn waiting(app: &mut App) {
    crate::report_box_scenes::ready(app, false);
    if let Some(main) = app.main_mut() {
        main.close_report_box();
        main.show_report_button(false);
        main.open_settings(Page::Reports);
        main.show_reports(&reports());
    }
}

/// The settings at Reports.
pub fn page(app: &mut App, dark: bool) {
    settings_scenes::page(app, dark, Page::Reports);
    if let Some(main) = app.main_mut() {
        main.show_reports(&reports());
    }
}

fn open(app: &mut App, dark: bool, id: &str) {
    page(app, dark);
    if let Some(main) = app.main_mut() {
        main.show_report(id);
    }
}
