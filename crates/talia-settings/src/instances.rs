//! Which provider instances are on, and which one writes titles
//! (`contracts/settings.ts`, `shared/serverSettings.ts:44-112`).

use serde_json::{Value, json};

use crate::value::{bool_at, object, set, str_at};

const DEFAULT_DISABLED_DRIVERS: [&str; 7] = [
    "cursor",
    "fx",
    "kiro",
    "muse",
    "pi",
    "opencode",
    "antigravity",
];

const TEXT_GENERATION_FALLBACK_DRIVERS: [&str; 7] = [
    "codex",
    "claudeAgent",
    "cursor",
    "muse",
    "pi",
    "opencode",
    "antigravity",
];

/// `resolveProviderInstanceEnabled`.
pub(crate) fn instance_enabled(driver: &str, instance: Option<&Value>) -> bool {
    if driver == "grok" {
        return false;
    }
    let enabled = instance.and_then(|i| bool_at(i, "enabled"));
    let configured = instance
        .and_then(|i| i.get("config"))
        .and_then(|config| bool_at(config, "enabled"));
    if enabled == Some(false) || configured == Some(false) {
        return false;
    }
    enabled
        .or(configured)
        .unwrap_or_else(|| !DEFAULT_DISABLED_DRIVERS.contains(&driver))
}

/// `resolveTextGenerationSelectionEnabled` without a project.
fn selection_enabled(settings: &Value, instance_id: &str) -> bool {
    let generator = object(settings, "textGenerators").and_then(|g| g.get(instance_id));
    if let Some(enabled) = generator.and_then(|g| bool_at(g, "enabled")) {
        return enabled;
    }
    match object(settings, "providerInstances").and_then(|i| i.get(instance_id)) {
        Some(instance) => instance_enabled(
            str_at(instance, "driver").unwrap_or_default(),
            Some(instance),
        ),
        None => matches!(instance_id, "codex" | "claudeAgent"),
    }
}

fn default_text_generation_model(driver: &str) -> &'static str {
    match driver {
        "codex" => "gpt-6-luna",
        "antigravity" => "antigravity-default",
        "claudeAgent" => "claude-haiku-5-5",
        "cursor" => "composer-2.5",
        "opencode" => "opencode/big-pickle",
        "muse" | "pi" => "default",
        _ => "gpt-6-luna",
    }
}

fn has_custom_model(instance: Option<&Value>, slug: &str) -> bool {
    instance
        .and_then(|i| i.get("config"))
        .and_then(|config| config.get("customModels"))
        .and_then(Value::as_array)
        .is_some_and(|models| {
            models.iter().any(|model| {
                model
                    .as_str()
                    .or_else(|| str_at(model, "slug"))
                    .is_some_and(|own| !own.trim().is_empty() && own.trim() == slug)
            })
        })
}

/// `fallbackTextGenerationModelSelection`.
fn fallback_selection(settings: &Value) -> Option<Value> {
    let empty = crate::value::Object::new();
    let instances = object(settings, "providerInstances").unwrap_or(&empty);
    let thread_default = settings.get("defaultModelSelection");
    let defaults = TEXT_GENERATION_FALLBACK_DRIVERS
        .iter()
        .map(|driver| (*driver, *driver));
    let configured = instances.iter().filter_map(|(id, instance)| {
        let driver = str_at(instance, "driver")?;
        TEXT_GENERATION_FALLBACK_DRIVERS
            .contains(&driver)
            .then_some((id.as_str(), driver))
    });
    for (instance_id, driver) in defaults.chain(configured) {
        let instance = instances.get(instance_id);
        // A default instance id can be configured with another driver.
        if instance.is_some_and(|i| str_at(i, "driver") != Some(driver)) {
            continue;
        }
        let enabled = instance_enabled(
            instance.and_then(|i| str_at(i, "driver")).unwrap_or(driver),
            instance,
        );
        if !enabled {
            continue;
        }
        let custom = thread_default.filter(|selection| {
            str_at(selection, "instanceId") == Some(instance_id)
                && str_at(selection, "model").is_some_and(|model| has_custom_model(instance, model))
        });
        return Some(custom.cloned().unwrap_or_else(
            || json!({ "instanceId": instance_id, "model": default_text_generation_model(driver) }),
        ));
    }
    None
}

/// `resolveTextGenerationProvider`: a selection whose instance is off is
/// replaced by one that can run.
pub(crate) fn resolve_text_generation_provider(settings: &mut Value) {
    let selected = settings
        .get("textGenerationModelSelection")
        .and_then(|selection| str_at(selection, "instanceId"))
        .is_some_and(|id| selection_enabled(settings, id));
    if selected {
        return;
    }
    if let Some(fallback) = fallback_selection(settings) {
        set(settings, "textGenerationModelSelection", fallback);
    }
}
