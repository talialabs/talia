//! Setting up a project: made-up data for its pictures.

use serde_json::{Value, json};
use talia_native_client::trackers;

use crate::app::App;
use crate::app::settings::Page;
use crate::scenes::Scene;
use crate::{settings_scenes, trackers_scenes};

/// A server's configuration in which the first project sets its own model and workspace.
pub(crate) fn config() -> Value {
    let mut config = settings_scenes::config(46);
    config["environment"]["capabilities"]["projectOrganization"] = json!(true);
    config["environment"]["capabilities"]["appImport"] = json!(true);
    config["environment"]["capabilities"]["appImportKeys"] = json!(true);
    config["settings"]["projectSettingsOverrides"] = json!({"p1": {
        "defaultModelSelection": {"instanceId": "codex", "model": "gpt-6-sol"},
        "defaultThreadEnvMode": "worktree",
    }});
    config
}

fn chooser(app: &mut App, dark: bool) {
    settings_scenes::page(app, dark, Page::Projects);
    if let Some(main) = app.main_mut() {
        main.set_config(&config());
    }
}

fn project(app: &mut App, dark: bool) {
    chooser(app, dark);
    if let Some(main) = app.main_mut() {
        main.open_project_page("p1");
    }
}

fn picker(app: &mut App, dark: bool) {
    project(app, dark);
    if let Some(main) = app.main_mut() {
        main.open_icon_picker();
    }
}

/// The first project's page on GitHub, with two logins to choose from.
fn account(app: &mut App, dark: bool) {
    chooser(app, dark);
    if let Some(main) = app.main_mut() {
        trackers_scenes::checkouts(main);
        main.open_project_page("p1");
        main.may_write_project_account(true);
        let logins = trackers_scenes::two_logins();
        trackers_scenes::answer(main, trackers::DISCOVER, Ok(logins));
        // The scene's server has just connected, so the settings are read again.
        let settings = main.server_config().settings().clone();
        trackers_scenes::answer(main, "server.getSettings", Ok(settings));
    }
}

pub(crate) const ALL: &[(&str, Scene)] = &[
    ("projects", |app| chooser(app, false)),
    ("projects-dark", |app| chooser(app, true)),
    ("project-settings", |app| project(app, false)),
    ("project-account", |app| account(app, false)),
    ("project-settings-dark", |app| project(app, true)),
    ("project-icon-picker", |app| picker(app, false)),
    ("project-icon-picker-dark", |app| picker(app, true)),
];
