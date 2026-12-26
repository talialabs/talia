//! Devices that come in through Talia Connect: made-up data for the pictures of their rows, their
//! question and their messages. The codes and the addresses are invented.

use serde_json::{Value, json};
use talia_native_client::access::{READ, WRITE};
use talia_native_client::{Event, News};

use crate::app::{App, Main};
use crate::scenes::Scene;
use crate::{access_scenes, settings_scenes, spread_scenes, usage_scenes};

pub(crate) const ALL: &[(&str, Scene)] = &[
    ("access-connect", |app| rows(app, false)),
    ("access-connect-dark", |app| rows(app, true)),
    ("access-connect-revoke", |app| revoke(app, false)),
    ("access-connect-revoke-dark", |app| revoke(app, true)),
    ("connect-device-waits", |app| waits(app, false)),
    ("connect-device-waits-dark", |app| waits(app, true)),
    ("connect-device-new", |app| new(app, false)),
    ("connect-device-new-dark", |app| new(app, true)),
];

/// A device that waits, as its pairing link in the server's list.
#[must_use]
pub fn request(id: &str, code: &str, client: &Value) -> Value {
    json!({"id": id, "scopes": [], "permissions": [], "subject": "cloud-connect",
        "createdAt": "2026-12-21T11:58:00.000Z", "expiresAt": "2026-12-21T12:08:00.000Z",
        "connectDeviceRequest": {"verificationCode": code, "client": client}})
}

#[must_use]
pub fn trusted(key: &str, code: &str, approved: &str, client: &Value) -> Value {
    json!({"proofKeyThumbprint": key, "verificationCode": code, "approvedAt": approved,
        "client": client})
}

#[must_use]
pub fn snapshot(requests: &[Value], trusted: &[Value]) -> Value {
    let mut said = access_scenes::snapshot();
    let mut clients = said["payload"]["clientSessions"].take();
    said["payload"]["clientSessions"] = json!([clients[0].take()]);
    said["payload"]["pairingLinks"] = json!(requests);
    said["payload"]["connectDevices"] = json!(trusted);
    said
}

fn tablet() -> Value {
    json!({"label": "Tablet", "deviceType": "tablet", "os": "iPadOS", "browser": "Safari",
        "ipAddress": "192.0.2.31"})
}

fn laptop() -> Value {
    json!({"label": "Travel laptop", "deviceType": "desktop", "os": "macOS",
        "ipAddress": "198.51.100.8"})
}

pub fn requires(main: &mut Main, on: bool) {
    let mut config = main.server_config().value().clone();
    config["settings"]["requireConnectDeviceApproval"] = json!(on);
    main.set_config(&config);
}

/// The page with two devices that wait and two that are trusted.
fn rows(app: &mut App, dark: bool) {
    access_scenes::open(app, dark, "https://box.example.ts.net");
    if let Some(main) = app.main_mut() {
        main.set_config(&settings_scenes::config(46));
        requires(main, true);
        main.access_event(&snapshot(
            &[
                request("first", "K7QF-3M2X", &tablet()),
                request(
                    "second",
                    "R4TN-8W5C",
                    &json!({"os": "Linux", "browser": "Firefox"}),
                ),
            ],
            &trusts(),
        ));
    }
}

fn trusts() -> [Value; 2] {
    let phone = json!({"label": "Phone", "deviceType": "mobile", "os": "iOS",
        "ipAddress": "192.0.2.14"});
    [
        trusted("laptop", "H2VD-6P9J", "2026-12-18T09:30:00.000Z", &laptop()),
        trusted("phone", "B8XA-4N7G", "2026-12-20T16:12:00.000Z", &phone),
    ]
}

/// The question before a trusted device is revoked, while approval is off.
fn revoke(app: &mut App, dark: bool) {
    access_scenes::open(app, dark, "https://box.example.ts.net");
    let now = app.now;
    if let Some(main) = app.main_mut() {
        requires(main, false);
        main.access_event(&snapshot(&[], &trusts()));
        main.ask_revoke_trusted("laptop", now);
    }
}

/// What a server's stream says to the part of the app that watches it.
pub fn heard(main: &mut Main, event: Value) {
    usage_scenes::session_with(main, &[READ, WRITE]);
    if let Some(number) = main.watches_devices() {
        let news = News::Values(vec![event]);
        main.heard(Event::Streamed { number, news });
    }
}

/// Both machines are there and connected, "Desk" on the window.
fn machines(app: &mut App, dark: bool, on: bool, mut say: impl FnMut(&str) -> Value) {
    spread_scenes::spread(app, dark);
    let now = app.time();
    for server in ["env-desk", "env-tower"] {
        if let Some(main) = app.server_mut(server) {
            main.note_access_time(now);
            requires(main, on);
            heard(main, say(server));
        }
    }
}

/// A device asks to come in to "Tower", which is not on the window.
fn waits(app: &mut App, dark: bool) {
    machines(app, dark, true, |server| {
        let asks = request("first", "K7QF-3M2X", &tablet());
        let asks = if server == "env-tower" {
            vec![asks]
        } else {
            vec![]
        };
        snapshot(&asks, &[])
    });
}

/// A device came in to both, which ask nobody first.
fn new(app: &mut App, dark: bool) {
    app.devices_seen(&[("env-desk".to_owned(), 0), ("env-tower".to_owned(), 0)]);
    machines(app, dark, false, |_| {
        let came = trusted("laptop", "H2VD-6P9J", "2026-12-21T11:59:00.000Z", &laptop());
        snapshot(&[], &[came])
    });
}
