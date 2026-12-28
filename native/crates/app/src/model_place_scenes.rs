//! The lists of models that settings have open: made-up data for their pictures and tests.

use std::rc::Rc;

use serde_json::{Value, json};
use talia_native_client::text_generators::TASKS;

use crate::app::model_picker::{Part, Place, Whose};
use crate::app::settings::Page;
use crate::app::text_generators::List;
use crate::app::{App, Main};
use crate::scenes::Scene;
use crate::threads_page::default_model;
use crate::trackers_writing_view::writer_model;
use crate::{
    everywhere_scenes, fault_reports_scenes, fault_reports_view, project_setup_scenes,
    project_setup_view, providers_scenes, schedule_form_view, scheduled_scenes, settings_scenes,
    text_generators_view, trackers_scenes,
};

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
    ("settings-writer-generator", |app| {
        text_generator(app, false)
    }),
    ("settings-writer-generator-dark", |app| {
        text_generator(app, true);
    }),
    ("settings-project-account-off", |app| {
        account_off(app, false);
    }),
    ("settings-project-account-off-dark", |app| {
        account_off(app, true);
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
    ("project-model-list", |app| project(app, false, Part::Model)),
    ("project-model-list-dark", |app| {
        project(app, true, Part::Model);
    }),
    ("project-model-effort", |app| {
        project(app, false, Part::Options);
    }),
    ("task-model-list", |app| task(app, false)),
    ("task-model-list-dark", |app| task(app, true)),
    ("report-model-list", |app| report(app, false)),
    ("report-model-list-dark", |app| report(app, true)),
    ("generator-model-list", |app| generator(app, false)),
    ("generator-model-list-dark", |app| generator(app, true)),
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
    // As the server has it for every account that a person added.
    for (id, driver) in [
        ("claude_spare", "claudeAgent"),
        ("words", "opencode"),
        ("hands", "cursor"),
    ] {
        settings["providerInstances"][id] = json!({"driver": driver, "enabled": true});
    }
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

/// The settings of a project that has an account switched off, which the choices for all are on.
fn account_off(app: &mut App, dark: bool) {
    threads(app, dark);
    if let Some(main) = app.main_mut() {
        let mut config = main.server_config().value().clone();
        // The model that takes over the texts.
        let luna = json!({"slug": "gpt-6-luna", "name": "GPT-6 Luna"});
        for one in config["providers"].as_array_mut().into_iter().flatten() {
            if one["instanceId"] == "codex"
                && let Some(models) = one["models"].as_array_mut()
            {
                models.push(luna.clone());
            }
        }
        let settings = &mut config["settings"];
        settings["textGenerationModelSelection"] = settings["defaultModelSelection"].clone();
        settings["projectSettingsOverrides"]["p1"]["providerInstances"] =
            json!({"claude_spare": {"enabled": false}});
        main.set_config(&config);
        main.set_settings_scope(Some("p1".to_owned()));
    }
}

/// The list of what writes commit messages, at a text generator that is on.
fn text_generator(app: &mut App, dark: bool) {
    writer(app, dark);
    if let Some(main) = app.main_mut() {
        let mut config = main.server_config().value().clone();
        config["settings"]["textGenerators"] = json!({"openai": {"kind": "openaiCompatible",
            "baseUrl": "https://api.openai.com/v1", "apiKey": "", "enabled": true}});
        config["settings"]["sourceControlWriterModelSelection"] =
            json!({"instanceId": "openai", "model": "gpt-6-luna"});
        main.set_config(&config);
        let models = List::Ready(providers_scenes::some_models());
        main.generators.lists.insert("openai".to_owned(), models);
    }
    open(app, writer_model(), Part::Model);
}

/// A scene of another file, to go on from.
fn from(app: &mut App, of: &[(&str, Scene)], name: &str) {
    if let Some((_, fill)) = of.iter().find(|(scene, _)| *scene == name) {
        fill(app);
    }
}

/// A list on the page of a project that has a model of its own.
fn project(app: &mut App, dark: bool, part: Part) {
    let name = if dark {
        "project-settings-dark"
    } else {
        "project-settings"
    };
    from(app, project_setup_scenes::ALL, name);
    if let Some(main) = app.main_mut() {
        let mut config = main.server_config().value().clone();
        give(&mut config);
        if matches!(part, Part::Options) {
            // The other model of the project has none.
            let chosen = config["settings"]["defaultModelSelection"].clone();
            config["settings"]["projectSettingsOverrides"]["p1"]["defaultModelSelection"] = chosen;
        }
        main.set_config(&config);
    }
    open(app, project_setup_view::project_model("p1"), part);
}

/// The list of a new task's dialog.
fn task(app: &mut App, dark: bool) {
    scheduled_scenes::page(app, dark, &scheduled_scenes::list());
    if let Some(main) = app.main_mut() {
        give_main(main);
        main.new_task();
    }
    open(app, schedule_form_view::task_model(), Part::Model);
}

/// The list of who writes a report, with the line for any of them.
fn report(app: &mut App, dark: bool) {
    fault_reports_scenes::page(app, dark);
    if let Some(main) = app.main_mut() {
        main.set_config(&fault_reports_scenes::writers());
    }
    open(app, fault_reports_view::writer_model(), Part::Model);
}

/// The list of a text task in the form of a text generator, at that generator.
fn generator(app: &mut App, dark: bool) {
    let name = if dark {
        "generators-use-dark"
    } else {
        "generators-use"
    };
    from(app, providers_scenes::ALL, name);
    let (key, label) = TASKS[0];
    open(
        app,
        text_generators_view::task_model(key, label),
        Part::Model,
    );
    if let Some(main) = app.main_mut() {
        main.show_model_tab(Whose::Place, Some("openai".to_owned()));
    }
}

/// "Tower", which gets what is changed on "Desk", has no Codex.
fn not_everywhere(app: &mut App) {
    from(app, everywhere_scenes::ALL, "settings-everywhere-threads");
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
