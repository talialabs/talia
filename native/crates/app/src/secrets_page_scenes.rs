//! Settings, Secrets: made-up data for its pictures.

use serde_json::{Value, json};

use crate::app::App;
use crate::app::settings::Page;
use crate::scenes::Scene;
use crate::settings_scenes;

pub(crate) const ALL: &[(&str, Scene)] = &[
    ("settings-secrets", |app| page(app, false)),
    ("settings-secrets-dark", |app| page(app, true)),
    ("settings-secrets-long", |app| long(app, false)),
    ("settings-secrets-none", |app| none(app, false)),
    ("settings-secrets-add", |app| add(app, false)),
    ("settings-secrets-add-dark", |app| add(app, true)),
    ("settings-secrets-remove", |app| remove(app, false)),
    ("settings-secrets-remove-dark", |app| remove(app, true)),
];

/// The settings of a server with two providers, one of them read from, and a third of a kind
/// this app does not know.
#[must_use]
pub fn config() -> Value {
    let mut config = settings_scenes::config(46);
    config["featureFlags"] = json!({"secretProviders": true});
    config["secretProviderSettings"] = true.into();
    config["environment"] = json!({"label": "harbour"});
    let from =
        |provider: &str, reference: &str| json!({"provider": provider, "reference": reference});
    let provider = |label: &str, account: &str| json!({"kind": "one_password", "label": label, "config": {"account": account}});
    let settings = &mut config["settings"];
    settings["secretProviders"] = json!({
        "work": provider("Work", "example-team.1password.example"),
        "personal": provider("Personal", "my.1password.example"),
        "cellar": {"kind": "keeper_of_keys", "label": "Cellar", "config": {}},
    });
    settings["providerInstances"] = json!({
        "codex": {"driver": "codex", "displayName": "Codex, charts", "environment": [
            {"name": "CHART_KEY", "value": "", "sensitive": true,
             "secret": from("work", "op://vault/charts/key")},
        ]},
    });
    settings["cloudSpeechCredentials"] = json!({"openai": from("work", "op://vault/voice/key")});
    config
}

fn show(app: &mut App, dark: bool, config: &Value) {
    settings_scenes::limits(app, dark, 46);
    if let Some(main) = app.main_mut() {
        main.set_config(config);
        main.open_settings(Page::Secrets);
        main.may_change_secrets(Some(true));
    }
}

/// The settings at Secrets, for a session that may change them.
pub fn page(app: &mut App, dark: bool) {
    show(app, dark, &config());
}

/// Names with no place to break, and with more words than one line has room for.
fn long(app: &mut App, dark: bool) {
    let mut config = config();
    let all = &mut config["settings"]["secretProviders"];
    all["work"]["label"] = "The long-forgotten lighthouse keepers of the northern harbour".into();
    all["personal"]["label"] = "the_long_forgotten_keepers_of_the_harbour_lights".into();
    show(app, dark, &config);
}

fn none(app: &mut App, dark: bool) {
    let mut config = config();
    config["settings"]["secretProviders"] = json!({});
    show(app, dark, &config);
}

/// The dialog of a new provider, with a name written.
fn add(app: &mut App, dark: bool) {
    page(app, dark);
    if let Some(main) = app.main_mut() {
        main.open_secret_provider(None);
        if let Some(editor) = main.secret_editor_mut() {
            editor.name.replace_text("Archive");
        }
    }
}

fn remove(app: &mut App, dark: bool) {
    page(app, dark);
    if let Some(main) = app.main_mut() {
        main.ask_remove_secret_provider("work");
    }
}
