//! Made-up data for pictures of signing a provider in again.

use serde_json::{Value, json};

use crate::app::App;
use crate::app::settings::Page;
use crate::settings_scenes;

/// The configuration of the settings' scenes with Claude's login gone.
#[must_use]
pub fn config(signed_in: bool) -> Value {
    let mut config = settings_scenes::config(46);
    let claude = &mut config["providers"][0];
    claude["setup"] = json!({"canAuthenticate": true});
    if signed_in {
        claude["auth"]["canLogout"] = true.into();
    } else {
        claude["status"] = "error".into();
        claude["message"] = "Claude is not signed in.".into();
        claude["auth"] = json!({"status": "unauthenticated"});
        claude["usageLimits"] = Value::Null;
    }
    config
}

/// A state of Claude's sign-in as the server sends it.
#[must_use]
pub fn state(phase: &str) -> Value {
    json!({"instanceId": "claudeAgent", "phase": phase, "flowId": null, "authorizationUrl": null,
        "expiresAt": null, "message": null,
        "methods": [{"id": "claudeai", "name": "Claude subscription"},
                    {"id": "console", "name": "Anthropic Console"},
                    {"id": "sso", "name": "Single sign-on"}]})
}

/// The state that shows the link and asks for the code.
#[must_use]
pub fn waiting() -> Value {
    let mut state = state("waiting");
    state["flowId"] = "flow-1".into();
    state["interaction"] = json!({"type": "browser", "id": "flow-1",
        "url": "https://claude.ai/oauth/authorize?invented=1", "requiresConsent": false,
        "acceptsCallback": true, "callbackKind": "code"});
    state
}

/// The state of a login that asks in a terminal, with what it has printed. The server says
/// `offset` once it keeps only the end of that.
#[must_use]
pub fn asking(output: &str, offset: Option<u64>) -> Value {
    let mut state = state("waiting");
    state["flowId"] = "flow-1".into();
    state["interaction"] = json!({"type": "terminal", "id": "terminal", "output": output});
    if let Some(offset) = offset {
        state["interaction"]["outputOffset"] = offset.into();
    }
    state
}

/// The thread with Claude signed out.
pub fn signed_out(app: &mut App, dark: bool) {
    settings_scenes::limits(app, dark, 46);
    if let Some(main) = app.main_mut() {
        main.set_config(&config(false));
    }
}

/// The providers' page at Claude, signed in or not.
pub fn account(app: &mut App, dark: bool, signed_in: bool) {
    signed_out(app, dark);
    if let Some(main) = app.main_mut() {
        main.set_config(&config(signed_in));
        main.open_settings(Page::Providers);
        main.show_provider("claudeAgent");
        main.signing(&state("idle"));
    }
}

/// The dialog at the step with the link and the code.
pub fn dialog(app: &mut App, dark: bool) {
    account(app, dark, false);
    if let Some(main) = app.main_mut() {
        main.open_sign_in("claudeAgent", false);
        main.signing(&waiting());
    }
}

/// The settings' configuration with a Codex that the server runs, signed in to ChatGPT or not.
#[must_use]
pub fn chatgpt_config(signed_in: bool) -> Value {
    let mut config = settings_scenes::config(46);
    let codex = &mut config["providers"][1];
    codex["setup"] = json!({"canAuthenticate": true});
    codex["auth"] = if signed_in {
        json!({"status": "authenticated", "label": "ChatGPT Plus Subscription",
            "email": "keeper@example.com", "canLogout": true})
    } else {
        codex["status"] = "error".into();
        json!({"status": "unauthenticated"})
    };
    config
}

/// The sign-in's state of that Codex, with the accounts the server has saved.
#[must_use]
pub fn chatgpt_state(phase: &str) -> Value {
    json!({"instanceId": "codex", "phase": phase, "flowId": null, "authorizationUrl": null,
        "expiresAt": null, "message": null,
        "methods": [
            {"id": "chatgpt", "name": "Sign in with ChatGPT",
             "accountEmail": "keeper@example.com"},
            {"id": "chatgpt-change-account", "name": "Use a different ChatGPT account"},
            {"id": "chatgpt-profile:one", "name": "keeper@example.com · Personal",
             "accountEmail": "keeper@example.com", "canRemove": false},
            {"id": "chatgpt-profile:two", "name": "ChatGPT account · Lighthouse",
             "canRemove": true}]})
}

/// The providers' page at that Codex.
pub fn chatgpt(app: &mut App, dark: bool, signed_in: bool) {
    signed_out(app, dark);
    if let Some(main) = app.main_mut() {
        main.set_config(&chatgpt_config(signed_in));
        main.open_settings(Page::Providers);
        main.show_provider("codex");
        main.signing(&chatgpt_state("idle"));
    }
}

/// The saved accounts, over the page.
pub fn accounts(app: &mut App, dark: bool) {
    chatgpt(app, dark, true);
    if let Some(main) = app.main_mut() {
        main.open_account_picker("codex");
    }
}
