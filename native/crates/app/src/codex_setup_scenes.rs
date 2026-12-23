//! Made-up data for pictures of a Codex that the server installs and runs.

use serde_json::{Value, json};

use crate::app::App;
use crate::app::settings::Page;
use crate::scenes::Scene;
use crate::sign_in_scenes;

pub(crate) const ALL: &[(&str, Scene)] = &[
    ("codex-install", |app| installing(app, false)),
    ("codex-install-dark", |app| installing(app, true)),
    ("codex-managed", |app| managed(app, false)),
    ("codex-managed-dark", |app| managed(app, true)),
    ("codex-account", |app| adding(app, false)),
    ("codex-account-dark", |app| adding(app, true)),
];

/// The server's configuration with a Codex it installs, not yet signed in to ChatGPT.
#[must_use]
pub fn config(signed_in: bool) -> Value {
    let mut config = sign_in_scenes::chatgpt_config(signed_in);
    config["settings"]["providerInstances"]["codex"] = json!({"driver": "codex", "enabled": true,
        "config": {"enabled": true, "setupMode": "managed"}});
    let codex = &mut config["providers"][1];
    codex["setup"] = json!({"canAuthenticate": true, "canInstall": true});
    codex["runtimePaths"] = json!({"homePath": "/home/keeper/.codex", "shadowHomePath": null});
    config
}

/// A state of that Codex's install as the server sends it.
#[must_use]
pub fn state(phase: &str, installed: Option<&str>) -> Value {
    let running = matches!(phase, "downloading" | "extracting" | "verifying");
    json!({"driver": "codex", "operationId": running.then_some("install-1"), "phase": phase,
        "downloadedBytes": if running { 41_960_000 } else { 0 },
        "totalBytes": running.then_some(98_000_000), "version": "0.151.0",
        "installedVersion": installed,
        "executablePath": installed.map(|_| "/home/keeper/.talia/codex/bin/codex"),
        "source": "managed", "canRemove": installed.is_some(), "message": null})
}

fn page(app: &mut App, dark: bool, signed_in: bool, install: &Value) {
    sign_in_scenes::signed_out(app, dark);
    let Some(main) = app.main_mut() else {
        return;
    };
    main.set_config(&config(signed_in));
    main.open_settings(Page::Providers);
    main.show_provider("codex");
    let mut auth = sign_in_scenes::chatgpt_state("idle");
    auth["methods"] = json!([{"id": "chatgpt", "name": "Sign in with ChatGPT"},
        {"id": "chatgpt-change-account", "name": "Use a different ChatGPT account"}]);
    main.signing(&auth);
    main.hear_codex_install(install);
}

/// The provider's page while Codex is downloaded.
pub fn installing(app: &mut App, dark: bool) {
    page(app, dark, false, &state("downloading", None));
}

/// The page of a signed-in one with a newer Codex to be had.
pub fn managed(app: &mut App, dark: bool) {
    page(app, dark, true, &state("idle", Some("0.150.0")));
}

/// The dialog that adds another ChatGPT account.
pub fn adding(app: &mut App, dark: bool) {
    page(app, dark, true, &state("idle", Some("0.151.0")));
    if let Some(main) = app.main_mut() {
        main.open_add_provider();
        main.open_codex_account();
    }
}
