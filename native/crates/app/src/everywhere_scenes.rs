//! The settings of two servers at once: made-up data for its pictures and tests. "Desk" is shown,
//! "Tower" has the same projects and another account for new threads.

use serde_json::json;

use crate::app::settings::Page;
use crate::app::{App, Main};
use crate::scenes::Scene;
use crate::{device_settings_scenes, settings_scenes, spread_scenes};

fn page(app: &mut App, dark: bool, page: Page) {
    spread_scenes::spread(app, dark);
    let mut config = settings_scenes::config(46);
    let mut spare = config["providers"][0].clone();
    spare["instanceId"] = json!("claude_spare");
    spare["displayName"] = json!("Spare");
    if let Some(providers) = config["providers"].as_array_mut() {
        providers.push(spare);
    }
    // As a server has it for every account that a person added.
    config["settings"]["providerInstances"]["claude_spare"] =
        json!({"driver": "claudeAgent", "enabled": true});
    let model = |account: &str| json!({"instanceId": account, "model": "claude-opus-5-5"});
    config["settings"]["defaultModelSelection"] = model("claudeAgent");
    config["settings"]["storageCleanup"] = json!({"worktreeOnMerge": false});
    config["environment"]["capabilities"]["storageCleanup"] = json!(true);
    config["environment"]["capabilities"]["worktreesDirectory"] = json!(true);
    if let Some(main) = app.main_mut() {
        config["environment"]["label"] = json!("Desk");
        main.set_config(&config);
        main.open_settings(page);
    }
    config["environment"]["label"] = json!("Tower");
    config["settings"]["defaultModelSelection"] = model("claude_spare");
    config["settings"]["storageCleanup"]["worktreeOnMerge"] = json!(true);
    if let Some(tower) = app.scripted_aside("env-tower") {
        tower.set_config(&config);
    }
}

fn threads(app: &mut App) {
    page(app, false, Page::Threads);
}

fn threads_dark(app: &mut App) {
    page(app, true, Page::Threads);
}

fn worktrees(app: &mut App) {
    page(app, false, Page::Worktrees);
}

fn providers(app: &mut App) {
    page(app, false, Page::Providers);
}

/// Both have the Mac in the attic, "Tower" under an id of its own and with a host that "Desk" does
/// not have.
fn devices(app: &mut App) {
    page(app, false, Page::Devices);
    let host = |id: &str, label: &str, target: &str| json!({"kind": "ssh", "id": id, "label": label, "target": target});
    let attic = |id: &str| host(id, "Attic Mac", "builder@attic.test");
    if let Some(main) = app.main_mut() {
        device_settings_scenes::give(main, "Desk", json!([attic("attic")]));
    }
    if let Some(tower) = app.scripted_aside("env-tower") {
        let hosts = json!([attic("loft"), host("shed", "Shed", "shed.test")]);
        device_settings_scenes::give(tower, "Tower", hosts);
    }
}

/// Both can be cleaned, each by rules of its own.
fn maintenance(app: &mut App) {
    page(app, false, Page::Maintenance);
    let give = |main: &mut Main, removed: u64| {
        let mut config = main.server_config().value().clone();
        config["environment"]["capabilities"]["storageCleanupRun"] = json!(true);
        main.set_config(&config);
        main.set_may_run_cleanup(true);
        main.set_cleanup_report(&json!({
            "finishedAt": "2026-07-08T11:56:30.000Z", "bytesFreed": 0, "omittedCount": 0,
            "counts": {"removed": removed, "kept": 0, "failed": 0}, "entries": [],
        }));
    };
    if let Some(main) = app.main_mut() {
        give(main, 1);
    }
    if let Some(tower) = app.scripted_aside("env-tower") {
        give(tower, 2);
    }
}

/// The page of a project that both have, whose servers keep pins.
fn project(app: &mut App) {
    page(app, false, Page::Projects);
    let give = |main: &mut Main| {
        let mut config = main.server_config().value().clone();
        config["environment"]["capabilities"]["projectOrganization"] = json!(true);
        config["environment"]["capabilities"]["projectIconUploads"] = json!(true);
        main.set_config(&config);
    };
    if let Some(main) = app.main_mut() {
        give(main);
        let first = main.view.shell.projects[0].id.clone();
        main.open_project_page(&first);
    }
    if let Some(tower) = app.scripted_aside("env-tower") {
        give(tower);
    }
}

/// "Desk" has a picture that was chosen before servers kept such pictures.
fn picture(app: &mut App) {
    project(app);
    if let Some(main) = app.main_mut() {
        let shell = std::sync::Arc::make_mut(&mut main.view.shell);
        let project = std::sync::Arc::make_mut(&mut shell.projects[0]);
        project.favicon_path = Some("/srv/pictures/mark.png".to_owned());
    }
}

/// Both have actions of their own, and the page asks whether "Tower" is to have those of "Desk".
fn actions(app: &mut App) {
    project(app);
    let give = |main: &mut Main, list: serde_json::Value| {
        let mut config = main.server_config().value().clone();
        config["settings"]["projectSettingsFolded"] = json!(true);
        config["settings"]["defaultProjectScripts"] = list;
        main.set_config(&config);
    };
    let action = |id: &str, name: &str, command: &str, setup: bool| {
        json!({"id": id, "name": name, "command": command, "icon": "play",
            "runOnWorktreeCreate": setup})
    };
    let lint = action("lint", "Lint", "make lint", false);
    if let Some(main) = app.main_mut() {
        let test = action("test", "Test", "make test", false);
        let setup = action("setup", "Set up", "make tools", true);
        give(main, json!([test, lint, setup]));
    }
    if let Some(tower) = app.scripted_aside("env-tower") {
        let test = action("test", "Test", "make test SLOW=1", false);
        let lamp = action("lamp", "Light the lamp", "./lamp --on", false);
        give(tower, json!([test, lint, lamp]));
    }
    app.tend_action_copies();
    if let Some(main) = app.main_mut() {
        main.ask_same_actions();
    }
}

pub(crate) const ALL: &[(&str, Scene)] = &[
    ("settings-everywhere-threads", threads),
    ("settings-everywhere-threads-dark", threads_dark),
    ("settings-everywhere-worktrees", worktrees),
    ("settings-everywhere-providers", providers),
    ("settings-everywhere-devices", devices),
    ("settings-everywhere-maintenance", maintenance),
    ("settings-everywhere-project", project),
    ("settings-everywhere-picture", picture),
    ("settings-everywhere-actions", actions),
];
