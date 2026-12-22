//! Which model writes a text (`resolveProjectSettings`, then the fallback of
//! `TextGeneration.ts`). Only drivers
//! that somebody here can write with count.

use serde_json::{Value, json};
use talia_contracts::ServerSettings;
use talia_model::ModelSelection;

use super::TitleError;

/// `DEFAULT_TEXT_GENERATION_MODEL_BY_PROVIDER`, in the order they are tried.
const DEFAULT_MODELS: [(&str, &str); 3] = [
    ("codex", "gpt-6-luna"),
    ("claudeAgent", "claude-haiku-5-5"),
    ("antigravity", "antigravity-default"),
];
pub(super) const NO_GENERATOR: &str = "No text generation provider is available. Enable a provider that can generate text in Settings → Providers.";

pub struct Writer {
    pub instance: Value,
    pub selection: ModelSelection,
}

/// `own` is the setting with a model just for this kind of text. It counts when
/// that model can be used.
pub(crate) fn choose(
    typed: &ServerSettings,
    settings: &Value,
    project: &str,
    own: Option<&str>,
    writes: &dyn Fn(&str) -> bool,
) -> Result<Writer, TitleError> {
    let overrides = &settings["projectSettingsOverrides"][project];
    let enabled =
        |id: &str| talia_rules::resolve_project_provider_instance_enabled(typed, Some(project), id);
    let instances = &settings["providerInstances"];
    // A built-in instance has its driver's name.
    let driver_of = |id: &str| match instances.get(id) {
        Some(instance) => instance["driver"].as_str().unwrap_or_default().to_owned(),
        None => id.to_owned(),
    };
    let usable = |id: &str| writes(&driver_of(id)) && enabled(id);
    let is = |selection: &Value, test: &dyn Fn(&str) -> bool| {
        selection["instanceId"].as_str().is_some_and(test)
    };

    let own = own.and_then(|key| {
        let set = overrides.get(key);
        let set = set.filter(|set| set.is_null() || is(set, &enabled));
        set.or_else(|| settings.get(key))
            .filter(|chosen| is(chosen, &usable))
    });
    let chosen = own.unwrap_or_else(|| {
        overrides
            .get("textGenerationModelSelection")
            .filter(|set| is(set, &enabled))
            .unwrap_or(&settings["textGenerationModelSelection"])
    });
    let selection = if is(chosen, &usable) {
        chosen.clone()
    } else {
        let configured = instances.as_object().into_iter().flat_map(|i| i.keys());
        let id = DEFAULT_MODELS
            .iter()
            .map(|(driver, _)| *driver)
            .chain(configured.map(String::as_str))
            .find(|id| usable(id))
            .ok_or_else(|| TitleError(NO_GENERATOR.to_owned()))?;
        // A model of the user's own, chosen for new threads, is kept.
        let preferred = overrides
            .get("defaultModelSelection")
            .or_else(|| settings.get("defaultModelSelection"))
            .filter(|s| s["instanceId"] == id && has_own_model(&instances[id], &s["model"]));
        preferred.cloned().unwrap_or_else(|| {
            let driver = driver_of(id);
            let model = DEFAULT_MODELS.iter().find(|(of, _)| *of == driver);
            json!({ "instanceId": id, "model": model.map_or("default", |(_, model)| *model) })
        })
    };
    let instance = selection["instanceId"]
        .as_str()
        .and_then(|id| instances.get(id))
        .cloned()
        .unwrap_or(Value::Null);
    Ok(Writer {
        instance,
        selection: serde_json::from_value(selection)
            .map_err(|error| TitleError(error.to_string()))?,
    })
}

fn has_own_model(instance: &Value, model: &Value) -> bool {
    let custom = instance["config"]["customModels"].as_array();
    custom.into_iter().flatten().any(|own| {
        let slug = own.as_str().or_else(|| own["slug"].as_str());
        slug.is_some_and(|slug| Some(slug.trim()) == model.as_str())
    })
}
