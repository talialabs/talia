//! What a project's settings of models come to where the project has accounts of its own switched
//! off or on. The web app's `resolveProjectSettings` and `providerInstanceEntriesFor`.

use serde_json::{Value, json};

use crate::preferences;
use crate::spread;

const DEFAULT: &str = "defaultModelSelection";
const TEXT: &str = "textGenerationModelSelection";
const WRITER: &str = "sourceControlWriterModelSelection";
const GUIDE: &str = "reviewGuideModelSelection";

/// The programs that take over a text, the first that is on (`TEXT_GENERATION_FALLBACK_DRIVERS`),
/// each with the model it writes with.
const TAKE_OVER: [(&str, &str); 7] = [
    ("codex", "gpt-6-luna"),
    ("claudeAgent", "claude-haiku-5-5"),
    ("cursor", "composer-2.5"),
    ("muse", "default"),
    ("pi", "default"),
    ("opencode", "opencode/big-pickle"),
    ("antigravity", "antigravity-default"),
];

fn is_on(settings: &Value, project: &str, instance: &str) -> bool {
    spread::enabled(settings, project, &json!({ "instanceId": instance }))
}

/// Whether a text generator of this id is on; none where there is none. No project switches one.
fn generator(settings: &Value, instance: &str) -> Option<bool> {
    let api = settings["textGenerators"].get(instance)?;
    Some(api["enabled"] != false)
}

fn can_write(settings: &Value, project: &str, instance: &str) -> bool {
    generator(settings, instance).unwrap_or_else(|| is_on(settings, project, instance))
}

fn is_custom(settings: &Value, instance: &str, model: &str) -> bool {
    let own = &settings["providerInstances"][instance]["config"]["customModels"];
    let mut own = own.as_array().into_iter().flatten();
    own.any(|one| one == model || one["slug"] == model)
}

fn is_hidden(settings: &Value, instance: &str, model: &str) -> bool {
    let hidden = &settings["providerModelPreferences"][instance]["hiddenModels"];
    let mut hidden = hidden.as_array().into_iter().flatten();
    hidden.any(|one| one == model) && !is_custom(settings, instance, model)
}

/// What writes a text where the chosen account may not (`fallbackTextGenerationModelSelection`).
fn takes_over(settings: &Value, project: &str, default: &Value) -> Option<Value> {
    let instances = &settings["providerInstances"];
    let usual = TAKE_OVER
        .iter()
        .map(|(driver, model)| (*driver, *driver, *model));
    let own = instances.as_object().into_iter().flatten();
    let own = own.filter_map(|(id, one)| {
        let (driver, model) = TAKE_OVER
            .iter()
            .find(|(driver, _)| one["driver"] == *driver)?;
        Some((id.as_str(), *driver, *model))
    });
    let (id, _, model) = usual.chain(own).find(|(id, driver, _)| {
        let other = instances
            .get(*id)
            .is_some_and(|one| one["driver"] != *driver);
        !other && is_on(settings, project, id)
    })?;
    // A model that the person added themselves is what they mean on this account.
    let added = { default["model"].as_str() }
        .filter(|model| default["instanceId"] == id && is_custom(settings, id, model));
    Some(match added {
        Some(_) => default.clone(),
        None => json!({ "instanceId": id, "model": model }),
    })
}

/// The model that `key` holds for `project`: one of its own counts only while the project may use
/// its account. Its own nothing is one too: a default that is picked by itself.
fn model<'a>(held: &'a Value, project: &str, key: &str) -> &'a Value {
    let all = &held[key];
    let own = held["projectSettingsOverrides"][project].get(key);
    let Some(own) = own else {
        return all;
    };
    let Some(id) = own["instanceId"].as_str() else {
        return own;
    };
    let may = match key {
        TEXT | WRITER => can_write(held, project, id),
        _ => is_on(held, project, id),
    };
    let model = own["model"].as_str().unwrap_or_default();
    if !may || key == DEFAULT && is_hidden(held, id, model) {
        return all;
    }
    own
}

/// The default model that holds for `project`, for its page and for its new threads.
pub(crate) fn default_model<'a>(held: &'a Value, project: &str) -> &'a Value {
    model(held, project, DEFAULT)
}

/// The settings that hold for `project`.
fn settings(held: &Value, project: &str) -> Value {
    let mut all = preferences::effective(held, Some(project));
    let entry = &held["projectSettingsOverrides"][project];
    if entry.as_object().is_none_or(serde_json::Map::is_empty) {
        return all;
    }
    for key in [DEFAULT, TEXT, WRITER, GUIDE] {
        if entry.get(key).is_some() {
            all[key] = model(held, project, key).clone();
        }
    }
    let writes = all[TEXT]["instanceId"].as_str();
    if writes.is_some_and(|id| !can_write(held, project, id))
        && let Some(other) = takes_over(held, project, &all[DEFAULT])
    {
        all[TEXT] = other;
    }
    all
}

/// The configuration as it holds for `project`: its settings, and its accounts on or off. `held`:
/// the server's settings, with what is on its way.
pub(crate) fn config(whole: &Value, held: &Value, project: &str) -> Value {
    let mut config = whole.clone();
    if !config.is_object() {
        // It has not come yet.
        return config;
    }
    if !held.is_object() {
        // Without settings what the server tells counts, as in `spread::on`.
        return config;
    }
    config["settings"] = settings(held, project);
    for one in config["providers"].as_array_mut().into_iter().flatten() {
        one["enabled"] = spread::enabled(held, project, one).into();
    }
    config
}

/// Whether `project` can use just the accounts that the server tells of as on. It tells so of one
/// that is on in any project, too.
#[must_use]
pub fn as_told(whole: &Value, held: &Value, project: &str) -> bool {
    let providers = whole["providers"].as_array();
    let mut providers = providers.into_iter().flatten();
    !held.is_object()
        || providers.all(|one| (one["enabled"] == true) == spread::enabled(held, project, one))
}

/// Whether an account that the server tells of as on is off for the project.
#[must_use]
pub fn is_off(held: &Value, project: &str, provider: &Value) -> bool {
    held.is_object() && provider["enabled"] == true && !spread::enabled(held, project, provider)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog;
    use crate::schedule_form;
    use crate::settings::{Config, defaults, selection};
    use crate::text_generators::{self, Generator};
    use crate::threads;
    use crate::wire::ModelSelection;
    use crate::writers::{self, Known};

    #[test]
    fn a_project_gets_what_the_web_app_gives_it() {
        let recorded = include_str!("../tests/upstream/expected/project_accounts.json");
        let cases: Vec<Value> = serde_json::from_str(recorded).expect("recorded answers");
        assert!(cases.len() > 10);
        for case in cases {
            let name = &case["name"];
            let whole = json!({"providers": case["providers"], "settings": case["settings"]});
            let mut config = Config::default();
            config.apply(&json!({"type": "snapshot", "config": whole}));
            let config = config.in_project(&case["settings"], "p");
            for key in [DEFAULT, TEXT, WRITER, GUIDE] {
                let held = &config.settings()[key];
                assert_eq!(*held, case["held"][key], "{name}: {key}");
            }
            let entries = config.value()["providers"].as_array().into_iter().flatten();
            let on: Vec<&Value> = { entries.filter(|one| one["enabled"] == true) }
                .map(|one| &one["instanceId"])
                .collect();
            assert_eq!(json!(on), case["on"], "{name}");
            let default = defaults(&config).effective.map(|one| one.instance_id);
            assert_eq!(json!(default), case["default"], "{name}");
            // A new thread starts with what the page names.
            let started = threads::configured_model(&whole, "p");
            assert_eq!(started, selection(&case["held"][DEFAULT]), "{name}");

            let mut of_task = whole.clone();
            of_task["managedPolicy"] = case["policy"].clone();
            let of_task = schedule_form::first_choice(&of_task, "p");
            let of_task = of_task.as_ref().map_or(Value::Null, catalog::selection);
            assert_eq!(of_task, case["task"], "{name}: a scheduled task");

            let all = text_generators::all(config.settings());
            let all: Vec<(Generator, Known<'_>)> = { all.into_iter() }
                .map(|one| (one, Known::Nothing))
                .collect();
            let held: Vec<ModelSelection> = { [TEXT, WRITER].iter() }
                .filter_map(|key| selection(&config.settings()[*key]))
                .collect();
            for (key, reads) in [(TEXT, false), (WRITER, false), (GUIDE, true)] {
                let can = |one: &Value| {
                    one["supportsTextGeneration"] != false
                        && (!reads || one["investigatesCheckout"] != false)
                };
                let generators = if reads { &[][..] } else { &all[..] };
                let offered = writers::catalog(config.value(), can, generators, &held);
                let shown = writers::in_use(&offered, config.value(), key, can);
                let shown = shown.as_ref().map_or(Value::Null, catalog::selection);
                // With no account left the web app shows no model. Here the choice stays named.
                let wanted = match case["shown"][key]["model"] == "" {
                    true => &case["held"][key],
                    false => &case["shown"][key],
                };
                assert_eq!(shown, *wanted, "{name}: {key}");
            }
        }
    }
}
