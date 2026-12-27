//! The lists of models that settings have open: made-up data for their pictures and tests.

use std::rc::Rc;

use serde_json::{Value, json};

use crate::app::model_picker::{Part, Place, Whose};
use crate::app::settings::Page;
use crate::app::{App, Main};
use crate::scenes::Scene;
use crate::threads_page::default_model;
use crate::trackers_writing_view::writer_model;
use crate::{everywhere_scenes, settings_scenes, trackers_scenes};

pub(crate) const ALL: &[(&str, Scene)] = &[
    ("settings-model", |app| threads(app, false)),
    ("settings-model-dark", |app| threads(app, true)),
    ("settings-model-list", |app| {
        threads(app, false);
        open(app, default_model(), Part::Model);
    }),
    ("settings-model-list-dark", |app| {
        threads(app, true);
        open(app, default_model(), Part::Model);
    }),
    ("settings-model-effort", |app| {
        threads(app, false);
        open(app, default_model(), Part::Options);
    }),
    ("settings-model-effort-dark", |app| {
        threads(app, true);
        open(app, default_model(), Part::Options);
    }),
    ("settings-writer-model", |app| writer(app, false)),
    ("settings-writer-model-dark", |app| writer(app, true)),
    ("settings-writer-model-list", |app| {
        writer(app, false);
        open(app, writer_model(), Part::Model);
    }),
    ("settings-writer-model-list-dark", |app| {
        writer(app, true);
        open(app, writer_model(), Part::Model);
    }),
    ("settings-model-not-everywhere", not_everywhere),
];

fn open(app: &mut App, place: Place, part: Part) {
    if let Some(main) = app.main_mut() {
        main.toggle_place(&Rc::new(place), part);
    }
}

/// Two accounts of Claude's, Codex, a writer of text that reads no checkout and one that writes
/// none, with a model set in every place.
fn give(config: &mut Value) {
    let level = |id: &str, label: &str| json!({"id": id, "label": label});
    let mut levels = [
        level("low", "Low"),
        level("medium", "Medium"),
        level("high", "High"),
        level("max", "Max"),
    ];
    levels[1]["isDefault"] = true.into();
    let options = json!({"optionDescriptors": [
        {"id": "effort", "type": "select", "label": "Effort", "options": levels},
        {"id": "fastMode", "type": "boolean", "label": "Fast Mode"},
    ]});
    let Some(providers) = config["providers"].as_array_mut() else {
        return;
    };
    for model in providers[0]["models"].as_array_mut().into_iter().flatten() {
        model["capabilities"] = options.clone();
    }
    let mut spare = providers[0].clone();
    spare["instanceId"] = "claude_spare".into();
    spare["displayName"] = "Spare".into();
    spare["accentColor"] = "#3b82f6".into();
    let one = |id: &str, driver: &str, name: &str, model: Value| {
        json!({"instanceId": id, "driver": driver, "displayName": name, "enabled": true,
            "installed": true, "status": "ready", "models": [model]})
    };
    let mut words = one(
        "words",
        "opencode",
        "Words",
        json!({"slug": "qwen-4", "name": "Qwen 4"}),
    );
    words["investigatesCheckout"] = false.into();
    let mut hands = one(
        "hands",
        "cursor",
        "Hands",
        json!({"slug": "composer-3", "name": "Composer 3"}),
    );
    hands["supportsTextGeneration"] = false.into();
    providers.extend([spare, words, hands]);
    let chosen = json!({"instanceId": "claude_spare", "model": "claude-opus-5-5",
        "options": [{"id": "effort", "value": "high"}]});
    let settings = &mut config["settings"];
    settings["defaultModelSelection"] = chosen.clone();
    settings["fallbackModelSelection"] = json!({"instanceId": "codex", "model": "gpt-6-sol"});
    settings["textGenerationModelSelection"] =
        json!({"instanceId": "claudeAgent", "model": "claude-sonnet-5-5"});
    settings["sourceControlWriterModelSelection"] = chosen.clone();
    settings["reviewGuidesEnabled"] = true.into();
    settings["reviewGuideModelSelection"] = chosen;
}

fn give_main(main: &mut Main) {
    let mut config = main.server_config().value().clone();
    give(&mut config);
    main.set_config(&config);
}

fn threads(app: &mut App, dark: bool) {
    settings_scenes::page(app, dark, Page::Threads);
    if let Some(main) = app.main_mut() {
        give_main(main);
    }
}

fn writer(app: &mut App, dark: bool) {
    trackers_scenes::page(app, dark);
    if let Some(main) = app.main_mut() {
        give_main(main);
    }
}

/// "Tower", which gets what is changed on "Desk", has no Codex.
fn not_everywhere(app: &mut App) {
    let scene = { everywhere_scenes::ALL.iter() }
        .find(|(name, _)| *name == "settings-everywhere-threads");
    if let Some((_, fill)) = scene {
        fill(app);
    }
    if let Some(tower) = app.scripted_aside("env-tower") {
        let mut config = tower.server_config().value().clone();
        if let Some(providers) = config["providers"].as_array_mut() {
            providers.retain(|one| one["instanceId"] != "codex");
        }
        tower.set_config(&config);
    }
    open(app, default_model(), Part::Model);
    if let Some(main) = app.main_mut() {
        main.show_model_tab(Whose::Place, Some("codex".to_owned()));
    }
}
