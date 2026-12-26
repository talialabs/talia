//! Machines that ask to join the person's account: made-up ones for the pictures.

use serde_json::json;
use talia_native_client::connect::{HostRequest, SignIn};

use crate::app::App;
use crate::app::settings::Page;
use crate::connect_scenes;
use crate::scenes::Scene;

pub(crate) const ALL: &[(&str, Scene)] = &[
    ("join-message", |app| message(app, false)),
    ("join-message-dark", |app| message(app, true)),
    ("join-question", |app| question(app, false, 0)),
    ("join-question-dark", |app| question(app, true, 0)),
    ("join-question-no-match", |app| question(app, false, 2)),
    ("join-question-no-match-dark", |app| question(app, true, 2)),
    ("join-account", |app| account(app, false)),
    ("join-account-dark", |app| account(app, true)),
    ("join-first", |app| first(app, false)),
    ("join-first-dark", |app| first(app, true)),
];

/// What the service would say of one. Its key is `key`, and it says that it is `named`.
fn request(host: &str, status: &str, key: &str, named: &str) -> Option<HostRequest> {
    let said = json!({
        "requestId": format!("hr_{host}_1234567890abcdef"), "status": status,
        "environmentId": format!("environment-{host}"), "environmentPublicKey": key,
        "hostKeyThumbprint": named, "managedTunnelsEnabled": true,
        "reported": {"hostName": host, "platform": "linux", "arch": "x64", "version": "0.4.0"},
        "observed": {"country": "DE", "city": "Berlin", "asOrganization": "Example Net"},
        "createdAt": "2026-12-20T09:00:00.000Z", "lastSeenAt": "2026-12-20T09:00:00.000Z",
        "expiresAt": "2099-01-01T00:00:00.000Z", "decidedAt": null,
    });
    HostRequest::read(&said).ok()
}

/// One that waits, one that was let in, and one whose key is not the one it names.
fn all() -> Vec<HostRequest> {
    const KEY: &str = "ungWv48Bz-pBQUDeXa4iI7ADYaOWF3qctBD_YfIAFa0";
    let all = [
        request("shed", "pending", "YWJj", KEY),
        request("cellar", "approved", "YWJj", KEY),
        request("garage", "pending", "YWJk", KEY),
    ];
    all.into_iter().flatten().collect()
}

/// The message comes by itself, as in the app.
fn message(app: &mut App, dark: bool) {
    connect_scenes::signed_in(app, dark, Page::Home);
    if let Some(main) = app.main_mut() {
        main.close_settings();
    }
    app.show_requests(all(), None);
}

fn question(app: &mut App, dark: bool, review: usize) {
    message(app, dark);
    app.show_requests(all(), Some(review));
}

fn account(app: &mut App, dark: bool) {
    connect_scenes::account(app, dark);
    app.show_requests(all(), None);
}

/// Nobody has a server here yet, and the first machine asks.
fn first(app: &mut App, dark: bool) {
    app.dark = Some(dark);
    app.connect.shows(SignIn::In {
        id: "a-sign-in".to_owned(),
        user: Some("user_1".to_owned()),
        identity: Some("robin@example.org".to_owned()),
    });
    app.show_requests(all().into_iter().take(1).collect(), None);
}
