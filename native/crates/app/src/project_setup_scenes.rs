//! Setting up a project: made-up data for its pictures.

use std::sync::Arc;

use serde_json::{Value, json};
use talia_native_client::connection::State as Connection;
use talia_native_client::thread_pulls::identity::Identity;
use talia_native_client::{Machine, trackers};

use crate::app::second_machine::Then;
use crate::app::settings::Page;
use crate::app::{App, Main, Server};
use crate::folders_scenes::{fill, project as listed};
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

/// The project has actions: one with every sign there is and a shortcut, and a plain one.
fn actions(app: &mut App, dark: bool) {
    chooser(app, dark);
    let Some(main) = app.main_mut() else { return };
    let mut config = config();
    config["settings"]["projectSettingsFolded"] = json!(true);
    config["settings"]["defaultProjectScripts"] = json!([
        {"id": "serve", "name": "Serve the tide tables", "command": "make serve PORT=5173",
            "icon": "play", "runOnWorktreeCreate": true, "runOnSettle": true,
            "previewUrl": "http://localhost:5173"},
        {"id": "lint", "name": "Lint", "command": "make lint", "icon": "lint",
            "runOnWorktreeCreate": false},
    ]);
    config["keybindings"] = json!([{"command": "script.serve.run", "shortcut": {"key": "s",
        "metaKey": false, "ctrlKey": false, "shiftKey": true, "altKey": true, "modKey": true}}]);
    main.set_config(&config);
    main.open_project_page("p1");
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

/// The projects of one of three machines: the id, the name, the folder and the repository.
type Projects = &'static [(
    &'static str,
    &'static str,
    &'static str,
    Option<&'static str>,
)];

/// All three have the lighthouse. Two have a harbour, but not the same one, and both put the buoys
/// away. The notes are no repository, and only the machine that is away has the tide gauge.
const DESK: Projects = &[
    (
        "light",
        "Lighthouse",
        "/work/lighthouse",
        Some("lighthouse"),
    ),
    ("harbour", "Harbour", "/work/harbour", Some("harbour")),
    ("buoys", "Buoys", "/work/buoys", Some("buoys")),
    ("notes", "Notes", "/work/notes", None),
];
const TOWER: Projects = &[
    ("light", "Lighthouse", "/srv/lighthouse", Some("lighthouse")),
    ("harbour", "Harbour", "/srv/harbour", Some("harbour-maps")),
    ("buoys", "Buoys", "/srv/buoys", Some("buoys")),
];
const QUAY: Projects = &[
    (
        "light",
        "Lighthouse",
        "/home/keeper/light",
        Some("lighthouse"),
    ),
    (
        "tide",
        "Tide gauge",
        "/home/keeper/tide",
        Some("tide-gauge"),
    ),
];

fn give(main: &mut Main, name: &str, projects: Projects) {
    let id = |of: &str| format!("{}-{of}", name.to_lowercase());
    let made = projects.iter().map(|(of, title, folder, _)| {
        let mut made = listed(&id(of), title, folder, 2);
        if *of == "buoys" {
            made["archivedAt"] = json!("2026-12-20T08:00:00Z");
        }
        made
    });
    fill(main, made.collect(), Vec::new());
    let shell = Arc::make_mut(&mut main.view.shell);
    for (project, (.., folder, repository)) in shell.projects.iter_mut().zip(projects) {
        Arc::make_mut(project).repository_identity = repository.map(|repository| Identity {
            canonical_key: format!("example.test/keeper/{repository}"),
            root_path: Some((*folder).to_owned()),
            ..Identity::default()
        });
    }
    main.environment = name.into();
    main.origin = format!("https://{}.example.test", name.to_lowercase());
    main.view.connection = Connection::Connected { failures: 0 };
    let mut config = config();
    config["environment"]["label"] = json!(name);
    main.set_config(&config);
}

/// The list with three machines, one of them away.
fn machines(app: &mut App, dark: bool) {
    settings_scenes::page(app, dark, Page::Projects);
    if let Some(main) = app.main_mut() {
        give(main, "Desk", DESK);
    }
    app.name_scripted("env-desk");
    let known = |id: &str, label: &str| Machine {
        environment_id: id.to_owned(),
        label: label.to_owned(),
        origin: format!("https://{}.example.test", label.to_lowercase()),
        current: id == "env-desk",
    };
    app.machines.known = vec![
        known("env-desk", "Desk"),
        known("env-tower", "Tower"),
        known("env-quay", "Quay"),
    ];
    let screen = |name: &str, projects: Projects| {
        let mut other = Box::new(Main::new(Server::Scripted(Vec::new())));
        give(&mut other, name, projects);
        other
    };
    app.machines
        .hold_screen("env-tower", screen("Tower", TOWER));
    let mut quay = screen("Quay", QUAY);
    quay.view.connection = Connection::Waiting {
        failures: 3,
        reason: "https://quay.example.test cannot be reached".into(),
    };
    app.machines.hold_screen("env-quay", quay);
}

/// The page of the lighthouse, with its copies on the other two.
fn copies(app: &mut App, dark: bool) {
    machines(app, dark);
    if let Some(main) = app.main_mut() {
        main.open_project_page("desk-light");
    }
}

/// The question that brings the harbour to Tower, where a thread is to go on.
fn elsewhere(app: &mut App, dark: bool) {
    machines(app, dark);
    let Some(main) = app.main_mut() else { return };
    let mut config = main.server_config().value().clone();
    config["environment"]["capabilities"]["ignoredFileListing"] = json!(true);
    main.set_config(&config);
    let project = "desk-harbour";
    let shell = Arc::make_mut(&mut main.view.shell);
    for one in { shell.projects.iter_mut() }.filter(|one| one.id == project) {
        if let Some(identity) = &mut Arc::make_mut(one).repository_identity {
            identity.locator.remote_url = "git@example.test:keeper/harbour.git".to_owned();
        }
    }
    let thread = "horn".to_owned();
    app.ask_add_project(project, Some("env-tower"), Some(Then::Move { thread }));
    let files = json!({"files": [
        {"path": ".env", "byteLength": 312},
        {"path": "charts/soundings.db", "byteLength": 4_194_304},
        {"path": "notes/local.md", "byteLength": 2_048},
    ], "truncated": false});
    if let Some(main) = app.main_mut() {
        trackers_scenes::answer(main, "projects.listIgnoredFiles", Ok(files));
    }
}

pub(crate) const ALL: &[(&str, Scene)] = &[
    ("add-elsewhere", |app| elsewhere(app, false)),
    ("add-elsewhere-dark", |app| elsewhere(app, true)),
    ("projects", |app| chooser(app, false)),
    ("projects-dark", |app| chooser(app, true)),
    ("projects-machines", |app| machines(app, false)),
    ("projects-machines-dark", |app| machines(app, true)),
    ("project-copies", |app| copies(app, false)),
    ("project-settings", |app| project(app, false)),
    ("project-account", |app| account(app, false)),
    ("project-settings-dark", |app| project(app, true)),
    ("project-actions", |app| actions(app, false)),
    ("project-actions-dark", |app| actions(app, true)),
    ("project-icon-picker", |app| picker(app, false)),
    ("project-icon-picker-dark", |app| picker(app, true)),
];
