//! The open list of models: made-up data for its pictures.

use rune::TextEdit;
use serde_json::{Value, json};

use crate::app::model_picker::Whose;
use crate::app::{App, Main};
use crate::field::Menu;
use crate::scenes::{Scene, tools};

pub(crate) const ALL: &[(&str, Scene)] = &[
    ("model-favourites", |app| favourites(app, false)),
    ("model-favourites-dark", |app| favourites(app, true)),
    ("model-provider", |app| provider(app, false, "claudeAgent")),
    ("model-provider-dark", |app| {
        provider(app, true, "claudeAgent")
    }),
    ("model-backends", |app| provider(app, false, "opencode")),
    ("model-backends-dark", |app| provider(app, true, "opencode")),
    ("model-not-ready", |app| provider(app, false, "cursor")),
    ("model-not-ready-dark", |app| provider(app, true, "cursor")),
    ("model-setup", |app| set_up(app, false)),
    ("model-setup-dark", |app| set_up(app, true)),
    ("model-long-reason", |app| long_reason(app, false)),
    ("model-long-reason-dark", |app| long_reason(app, true)),
    ("model-search", |app| search(app, false)),
    ("model-search-dark", |app| search(app, true)),
    ("model-provider-missing", |app| missing(app, false)),
    ("model-provider-missing-dark", |app| missing(app, true)),
    ("model-unavailable", |app| unavailable(app, false)),
    ("model-unavailable-dark", |app| unavailable(app, true)),
    ("effort-list", |app| effort(app, false)),
    ("effort-list-dark", |app| effort(app, true)),
    ("access-list", |app| access(app, false)),
    ("access-list-dark", |app| access(app, true)),
];

/// The thread's provider is not installed: it keeps its list of models and their options.
fn missing(app: &mut App, dark: bool) {
    tools(app, dark);
    let effort = json!({"id": "effort", "type": "select", "label": "Effort", "options": [
        {"id": "low", "label": "Low"},
        {"id": "medium", "label": "Medium", "isDefault": true},
        {"id": "high", "label": "High"},
    ]});
    let mut config = config();
    config["providers"][0] = json!({
        "instanceId": "claudeAgent", "driver": "claudeAgent", "enabled": true, "installed": false,
        "status": "error", "message": "Claude Agent CLI (`claude`) was not found on PATH.",
        "models": [{"slug": "claude-opus-5-5", "name": "Claude Opus 5.5",
                    "capabilities": {"optionDescriptors": [effort]}}],
    });
    if let Some(main) = app.main_mut() {
        main.set_config(&config);
    }
}

/// The thread's Codex account is there and has no models: the list of what was chosen is open.
fn unavailable(app: &mut App, dark: bool) {
    tools(app, dark);
    let Some(main) = app.main_mut() else { return };
    let mut config = config();
    config["providers"][1]["status"] = "error".into();
    config["providers"][1]["models"] = json!([]);
    main.set_config(&config);
    main.choose_model("codex", "gpt-6");
    main.choose_option("reasoningEffort", "high".into());
    main.choose_option("serviceTier", "fast".into());
    main.open_menu(Menu::Options);
}

/// All that a model of Claude's can be set to.
fn effort(app: &mut App, dark: bool) {
    tools(app, dark);
    let level = |id: &str, label: &str| json!({"id": id, "label": label});
    let mut levels = vec![
        level("low", "Low"),
        level("medium", "Medium"),
        level("high", "High"),
        level("xhigh", "Extra High"),
        level("max", "Max"),
    ];
    levels[2]["isDefault"] = true.into();
    let mut config = config();
    config["providers"][0]["models"][0]["capabilities"] = json!({"optionDescriptors": [
        {"id": "effort", "type": "select", "label": "Effort", "options": levels},
        {"id": "ultracode", "type": "boolean", "label": "Ultracode"},
        {"id": "fastMode", "type": "boolean", "label": "Fast Mode"},
    ]});
    if let Some(main) = app.main_mut() {
        main.set_config(&config);
        main.choose_option("effort", "medium".into());
        main.open_menu(Menu::Options);
    }
}

fn access(app: &mut App, dark: bool) {
    tools(app, dark);
    if let Some(main) = app.main_mut() {
        main.open_menu(Menu::Access);
    }
}

/// Four providers: two that answer, one whose backends differ and one that is not signed in.
pub(crate) fn config() -> Value {
    let model = |slug: &str, name: &str| json!({"slug": slug, "name": name});
    let backend =
        |slug: &str, name: &str, of: &str| json!({"slug": slug, "name": name, "subProvider": of});
    let mut sonnet = model("claude-sonnet-5-5", "Claude Sonnet 5.5");
    sonnet["badge"] = "new".into();
    let mut older = model("claude-opus-4-5", "Claude Opus 4.5");
    older["isLegacy"] = true.into();
    json!({
        "providers": [
            {"instanceId": "claudeAgent", "driver": "claudeAgent", "enabled": true,
             "status": "ready",
             "models": [model("claude-opus-5-5", "Claude Opus 5.5"), sonnet,
                        model("claude-haiku-5-5", "Claude Haiku 5.5"), older]},
            {"instanceId": "codex", "driver": "codex", "enabled": true, "status": "ready",
             "updateRequiredModels": [
                 {"slug": "gpt-7", "name": "GPT-7", "minVersion": "0.150.0"}],
             "models": [model("gpt-6", "GPT-6"), model("gpt-6-mini", "GPT-6 Mini")]},
            {"instanceId": "cursor", "driver": "cursor", "enabled": true, "status": "error",
             "message": "Sign in to Cursor to use its models.", "models": []},
            {"instanceId": "opencode", "driver": "opencode", "enabled": true,
             "status": "warning",
             "subProviders": [{"name": "OpenRouter"},
                              {"name": "Zen", "unavailableReason": "No credit is left."}],
             "models": [backend("openrouter/qwen-4", "Qwen 4", "OpenRouter"),
                        backend("openrouter/kimi-k3", "Kimi K3", "OpenRouter"),
                        backend("zen/glm-6", "GLM-6", "Zen")]},
        ],
        "settings": {
            "providerInstances": {
                "cursor": {"driver": "cursor", "enabled": true},
                "opencode": {"driver": "opencode", "enabled": true},
            },
            "favorites": [
                {"provider": "claudeAgent", "model": "claude-sonnet-5-5"},
                {"provider": "codex", "model": "gpt-6"},
            ],
        },
    })
}

/// A thread with the list of models open.
fn open(app: &mut App, dark: bool) -> Option<&mut Main> {
    tools(app, dark);
    let main = app.main_mut()?;
    main.set_config(&config());
    main.open_menu(Menu::Model);
    Some(main)
}

fn favourites(app: &mut App, dark: bool) {
    open(app, dark);
}

fn provider(app: &mut App, dark: bool, instance: &str) {
    if let Some(main) = open(app, dark) {
        main.show_model_tab(Whose::Message, Some(instance.to_owned()));
        if instance == "opencode" {
            main.toggle_model_group(Whose::Message, "backend:opencode:OpenRouter");
        }
    }
}

/// A provider that is not signed in and that the server can sign in.
fn set_up(app: &mut App, dark: bool) {
    let mut config = config();
    config["providers"][2]["setup"] = json!({"canAuthenticate": true});
    if let Some(main) = open(app, dark) {
        main.set_config(&config);
        main.show_model_tab(Whose::Message, Some("cursor".to_owned()));
    }
}

/// Why a provider and a backend cannot be used, at length, a path without a space in it.
fn long_reason(app: &mut App, dark: bool) {
    let why = "Could not start the program. Check Settings, Providers, Binary path on the server: \
        /home/keeper/.local/share/programs/a-very-long-folder-name-without-any-space/another-one\
        /and-one-more-that-goes-on-and-on/and-on/bin/codex-of-the-long-name is not there.";
    let mut config = config();
    config["providers"][2]["message"] = why.into();
    config["providers"][3]["subProviders"][1]["unavailableReason"] = why.into();
    if let Some(main) = open(app, dark) {
        main.set_config(&config);
        main.show_model_tab(Whose::Message, Some("cursor".to_owned()));
    }
}

fn search(app: &mut App, dark: bool) {
    if let Some(main) = open(app, dark) {
        main.models.search = TextEdit::new("son");
        main.models_searched(Whose::Message);
    }
}
