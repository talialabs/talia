//! Settings, Devices: made-up data for its pictures.

use serde_json::{Value, json};

use crate::app::App;
use crate::app::settings::Page;
use crate::scenes::Scene;
use crate::{devices_scenes, settings_scenes};

pub(crate) const ALL: &[(&str, Scene)] = &[
    ("settings-devices", |app| page(app, false)),
    ("settings-devices-dark", |app| page(app, true)),
    ("settings-devices-off", |app| off(app, false)),
    ("settings-devices-add", |app| add(app, false)),
    ("settings-devices-add-dark", |app| add(app, true)),
];

fn config(on: bool) -> Value {
    let mut config = settings_scenes::config(46);
    config["environment"] = json!({"label": "harbour"});
    let settings = &mut config["settings"];
    settings["enableDeviceSupport"] = on.into();
    settings["enableAgentDeviceAccess"] = on.into();
    settings["deviceHosts"] = json!([
        {"kind": "ssh", "id": "attic", "label": "Attic Mac", "target": "builder@attic.test"},
        {"kind": "ssh", "id": "barn", "label": "Barn", "target": "barn", "port": 2222},
    ]);
    config
}

/// What the server says of its devices: its own machine, one that cannot be reached and one
/// that is ready.
#[must_use]
pub fn state() -> Value {
    let tool = |running: Value, required: &str, installed: &[&str]| {
        json!({"runningVersion": running, "requiredVersion": required,
               "installedVersions": installed})
    };
    let platforms = |ios: bool| {
        json!([
            {"platform": "ios", "available": ios,
             "reason": "iOS Simulators need a Mac with Xcode."},
            {"platform": "android", "available": true},
        ])
    };
    json!({
        "supportsHostRetry": true, "supportsToolUpdate": true, "supportsToolInspection": true,
        "hostStatus": "ready",
        "hostStatuses": {
            "local": {"status": "ready"},
            "attic": {"status": "ready"},
            "barn": {"status": "failed", "detail": "ssh: connect to host barn: No route to host"},
        },
        "hosts": [
            {"id": "local", "label": "This machine", "kind": "local",
             "platforms": platforms(false),
             "tools": {"hub": tool("1.4.0".into(), "1.4.0", &["1.4.0"]),
                       "agent": tool(Value::Null, "0.9.2", &["0.9.0"])}},
            {"id": "attic", "label": "Attic Mac", "kind": "ssh", "platforms": platforms(true)},
            {"id": "barn", "label": "Barn", "kind": "ssh", "platforms": []},
        ],
        "devices": [], "sessions": [], "onboardingCompleted": true, "agentAccessEnabled": true,
    })
}

fn show(app: &mut App, dark: bool, on: bool) {
    settings_scenes::limits(app, dark, 46);
    if let Some(main) = app.main_mut() {
        main.set_config(&config(on));
        main.open_settings(Page::Devices);
        main.may_change_devices(Some(true));
        main.sync_devices();
        devices_scenes::says(main, state());
    }
}

/// The settings at Devices, for a session that may change them.
pub fn page(app: &mut App, dark: bool) {
    show(app, dark, true);
}

fn off(app: &mut App, dark: bool) {
    show(app, dark, false);
}

/// The dialog of a new host, filled in.
fn add(app: &mut App, dark: bool) {
    page(app, dark);
    if let Some(main) = app.main_mut() {
        main.edit_device_host(None);
        main.show_ssh_options();
        if let Some(editor) = main.device_editor_mut() {
            editor.name.replace_text("Cellar");
            editor.target.replace_text("me@cellar.test");
        }
    }
}
