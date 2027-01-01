//! Settings, Devices: made-up data for its pictures.

use serde_json::{Value, json};
use talia_native_client::device_settings_clouds::Kind;

use crate::app::settings::Page;
use crate::app::{App, Main};
use crate::scenes::Scene;
use crate::{devices_scenes, settings_scenes};

pub(crate) const ALL: &[(&str, Scene)] = &[
    ("settings-devices", |app| page(app, false)),
    ("settings-devices-dark", |app| page(app, true)),
    ("settings-devices-off", |app| off(app, false)),
    ("settings-devices-add", |app| add(app, false)),
    ("settings-devices-add-dark", |app| add(app, true)),
    ("settings-devices-long", |app| long(app, false)),
    ("settings-devices-expo", |app| expo(app, false)),
    ("settings-devices-pool", |app| pool(app, false)),
    ("settings-devices-pool-dark", |app| pool(app, true)),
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
    settings["easDeviceHosts"] = json!([
        {"kind": "eas", "id": "cloud", "label": "Cloud phones", "accessToken": SAVED,
         "maxConcurrentSessions": 2, "maxSessionMinutes": 30, "idleMinutes": 10},
    ]);
    settings["simlockDeviceHostsEnabled"] = true.into();
    settings["simlockDeviceHosts"] = json!([
        {"kind": "simlock", "id": "pool", "label": "Shared pool",
         "gatewayUrl": "https://gateway.example.test:4700", "agentToken": SAVED,
         "maxLeases": 2, "maxLeaseMinutes": 60},
    ]);
    config
}

/// What the server sends for a saved key.
const SAVED: &str = "\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}";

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
        "supportsEasHosts": true, "supportsSimlockHosts": true,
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

/// The same for one of several servers, with these hosts reached over SSH.
pub(crate) fn give(main: &mut Main, name: &str, hosts: Value) {
    let mut config = config(true);
    config["environment"]["label"] = name.into();
    config["settings"]["deviceHosts"] = hosts;
    main.set_config(&config);
    main.sync_devices();
    devices_scenes::says(main, state());
    main.may_change_devices(Some(true));
}

/// The settings at Devices, for a session that may change them.
pub fn page(app: &mut App, dark: bool) {
    show(app, dark, true);
}

/// Names with no place to break, and with more words than one line has room for.
fn long(app: &mut App, dark: bool) {
    page(app, dark);
    if let Some(main) = app.main_mut() {
        let host = |id: &str, label: &str| json!({"kind": "ssh", "id": id, "label": label, "target": "keeper@the-long-forgotten-lighthouse.test"});
        let words = "The long-forgotten lighthouse keepers of the northern harbour";
        let unbroken = "the_long_forgotten_keepers_of_the_harbour_lights";
        give(
            main,
            "harbour",
            json!([host("attic", words), host("barn", unbroken)]),
        );
    }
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

/// The dialog of a new Expo host.
fn expo(app: &mut App, dark: bool) {
    page(app, dark);
    if let Some(main) = app.main_mut() {
        main.edit_cloud_host(Kind::Eas, None);
        if let Some(editor) = main.cloud_editor_mut() {
            editor.key.replace_text("made-up-key");
        }
    }
}

/// The dialog of a saved Simlock host.
fn pool(app: &mut App, dark: bool) {
    page(app, dark);
    if let Some(main) = app.main_mut() {
        main.edit_cloud_host(Kind::Simlock, Some("pool"));
    }
}
