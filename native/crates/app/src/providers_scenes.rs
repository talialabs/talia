//! Providers: several accounts, keys and variables, models, installing and updating: made-up data
//! for its pictures.

use serde_json::{Value, json};

use crate::app::App;
use crate::app::providers::Scope;
use crate::app::settings::Page;
use crate::scenes::Scene;
use crate::settings_scenes;

pub(crate) const ALL: &[(&str, Scene)] = &[
    ("providers-second", |app| second(app, false)),
    ("providers-second-dark", |app| second(app, true)),
    ("providers-add", |app| add(app, false, 0)),
    ("providers-add-dark", |app| add(app, true, 0)),
    ("providers-add-identity", |app| add(app, false, 1)),
    ("providers-add-identity-dark", |app| add(app, true, 1)),
    ("providers-add-config", |app| add(app, false, 2)),
    ("providers-add-config-dark", |app| add(app, true, 2)),
    ("providers-remove", |app| remove(app, false)),
    ("providers-remove-dark", |app| remove(app, true)),
];

/// A server with a second Claude account that has its own folder and variables.
fn config() -> Value {
    let mut config = settings_scenes::config(46);
    config["environment"] = json!({"label": "Lighthouse"});
    let work = json!({"instanceId": "claude_work", "driver": "claudeAgent",
        "displayName": "Work", "accentColor": "#16a34a", "enabled": true, "installed": true,
        "status": "ready", "version": "2.1.0",
        "auth": {"status": "authenticated", "label": "Team", "email": "harbour@example.com"},
        "models": [{"slug": "claude-opus-5-5", "name": "Claude Opus 5.5", "isDefault": true}]});
    if let Some(providers) = config["providers"].as_array_mut() {
        providers.push(work);
    }
    config["settings"]["providerInstances"] = json!({"claude_work": {
    "driver": "claudeAgent", "displayName": "Work", "accentColor": "#16a34a",
    "enabled": true, "config": {"homePath": "/home/keeper/.claude-work"},
    "environment": [
        {"name": "ANTHROPIC_BASE_URL", "value": "https://api.example.com",
         "sensitive": false},
        {"name": "ANTHROPIC_API_KEY", "value": "", "sensitive": true,
         "valueRedacted": true},
    ]}});
    config
}

fn open(app: &mut App, dark: bool) {
    settings_scenes::limits(app, dark, 46);
    if let Some(main) = app.main_mut() {
        main.set_config(&config());
        main.open_settings(Page::Providers);
    }
}

/// The second account's card, with its name, folder and variables.
pub(crate) fn second(app: &mut App, dark: bool) {
    open(app, dark);
    if let Some(main) = app.main_mut() {
        main.show_provider("claude_work");
    }
}

/// The wizard at one of its three steps, adding a third Claude account.
pub(crate) fn add(app: &mut App, dark: bool, step: usize) {
    open(app, dark);
    let Some(main) = app.main_mut() else {
        return;
    };
    main.open_add_provider();
    let claude = talia_native_client::providers::driver("claudeAgent");
    if let Some(claude) = claude {
        main.choose_driver(claude);
    }
    if step > 0
        && let Some(label) = main.provider_text_mut(Scope::Add, crate::app::providers::Text::Name)
    {
        label.replace_text("Night shift");
        main.follow_label();
    }
    main.go_to_step(step);
}

pub(crate) fn remove(app: &mut App, dark: bool) {
    second(app, dark);
    if let Some(main) = app.main_mut() {
        main.ask_remove_provider("claude_work", "claudeAgent", false);
    }
}
