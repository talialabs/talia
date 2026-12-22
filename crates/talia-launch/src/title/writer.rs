//! Which model writes a text (`resolveProjectSettings`, then the fallback of
//! `TextGeneration.ts`). Only drivers
//! that somebody here can write with count, and the model APIs set up in
//! settings.

use serde_json::{Value, json};
use talia_contracts::{
    ServerProviderAuthStatus, ServerProviderAvailability, ServerProviderState, ServerSettings,
};
use talia_kernel::ProviderSnapshot;
use talia_model::ModelSelection;
use talia_rules::{exhausted_usage_window, resolve_project_provider_instance_enabled};

use super::TitleError;

/// `TEXT_GENERATION_FALLBACK_DRIVERS` in the order they are tried, each with
/// the model that writes by default (`defaultTextGenerationModel`).
const DEFAULT_MODELS: [(&str, &str); 7] = [
    ("codex", "gpt-6-luna"),
    ("claudeAgent", "claude-haiku-5-5"),
    ("cursor", "composer-2.5"),
    ("muse", "default"),
    ("pi", "default"),
    ("opencode", "opencode/big-pickle"),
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
    // A model API has its own switch, and no driver.
    let api = |id: &str| settings["textGenerators"].get(id);
    let enabled = |id: &str| match api(id) {
        Some(api) => api["enabled"] != false,
        None => resolve_project_provider_instance_enabled(typed, Some(project), id),
    };
    let instances = &settings["providerInstances"];
    let usable = |id: &str| (api(id).is_some() || writes(driver_of(instances, id))) && enabled(id);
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
        let preferred = overrides.get("defaultModelSelection");
        let preferred = preferred.or_else(|| settings.get("defaultModelSelection"));
        fallback(instances, preferred, &|id, _| usable(id))
            .ok_or_else(|| TitleError(NO_GENERATOR.to_owned()))?
    };
    Writer::new(instances, selection)
}

/// The driver of an instance. A built-in one has its driver's name.
fn driver_of<'a>(instances: &'a Value, id: &'a str) -> &'a str {
    match instances.get(id) {
        Some(instance) => instance["driver"].as_str().unwrap_or_default(),
        None => id,
    }
}

impl Writer {
    fn new(instances: &Value, selection: Value) -> Result<Self, TitleError> {
        let instance = selection["instanceId"].as_str();
        let instance = instance.and_then(|id| instances.get(id)).cloned();
        Ok(Self {
            instance: instance.unwrap_or(Value::Null),
            selection: serde_json::from_value(selection)
                .map_err(|error| TitleError(error.to_string()))?,
        })
    }
}

/// `fallbackTextGenerationModelSelection`. `usable` is asked about an instance
/// and a model.
fn fallback(
    instances: &Value,
    preferred: Option<&Value>,
    usable: &dyn Fn(&str, &str) -> bool,
) -> Option<Value> {
    let default_of = |driver: &str| {
        let found = DEFAULT_MODELS.iter().find(|(of, _)| *of == driver);
        found.map(|(_, model)| *model)
    };
    let built_in = { DEFAULT_MODELS.iter() }.filter_map(|(id, model)| {
        // An instance of another driver can have this name.
        (driver_of(instances, id) == *id).then_some((*id, *model))
    });
    let configured = instances.as_object().into_iter().flatten();
    let configured = configured.filter_map(|(id, instance)| {
        let model = default_of(instance["driver"].as_str()?)?;
        Some((id.as_str(), model))
    });
    built_in.chain(configured).find_map(|(id, model)| {
        // A model of the user's own, chosen for new threads, comes first.
        let own = preferred
            .filter(|it| it["instanceId"] == id && has_own_model(&instances[id], &it["model"]))
            .filter(|it| it["model"].as_str().is_some_and(|model| usable(id, model)));
        let default = || usable(id, model).then(|| json!({ "instanceId": id, "model": model }));
        own.cloned().or_else(default)
    })
}

/// Whether nobody is signed in there.
fn is_signed_out(provider: &ProviderSnapshot) -> bool {
    provider.auth.status == ServerProviderAuthStatus::Unauthenticated
}

/// Whether an instance has a model at all that writes texts, and this is one.
fn can_write(provider: &ProviderSnapshot, model: &str) -> bool {
    let mut models = provider.models.iter();
    let listed = models.find(|it| it.slug.as_str() == model);
    provider.supports_text_generation.flatten() != Some(false)
        && listed.is_none_or(|it| it.supports_text_generation.flatten() != Some(false))
}

/// What is known when a text is asked for.
pub(super) struct Situation<'a> {
    pub settings: &'a ServerSettings,
    /// What the last check of each instance found.
    pub providers: &'a [ProviderSnapshot],
    pub project: Option<&'a str>,
    /// Milliseconds since the Unix epoch.
    pub now: i64,
    pub writes: &'a dyn Fn(&str) -> bool,
}

impl Situation<'_> {
    fn provider(&self, id: &str) -> Option<&ProviderSnapshot> {
        { self.providers.iter() }.find(|it| it.instance_id.as_str() == id)
    }

    /// Who writes in place of an instance that cannot (`generate` of
    /// `TextGeneration.ts`): it is off, not installed, signed out, writes no
    /// texts, or its account is used up. `None` leaves the question where it
    /// is, also when nobody else can answer it. An agent that is asked and
    /// fails is not replaced: its error is the answer.
    pub fn stand_in(&self, selection: &ModelSelection) -> Result<Option<Writer>, TitleError> {
        let (id, model) = (selection.instance_id.as_str(), selection.model.as_str());
        let Some(selected) = self.provider(id) else {
            return Ok(None);
        };
        // Only a failed check counts: before the first one nothing is installed.
        let has_failed = selected.status == ServerProviderState::Error
            && (!selected.installed || is_signed_out(selected));
        let is_usable = selected.enabled
            && can_write(selected, model)
            && !has_failed
            && exhausted_usage_window(selected, self.now, model).is_none();
        if is_usable {
            return Ok(None);
        }
        let failed = |error: serde_json::Error| TitleError(error.to_string());
        let all = serde_json::to_value(self.settings).map_err(failed)?;
        let instances = &all["providerInstances"];
        let find = |usable: &dyn Fn(&str, &str) -> bool| {
            fallback(instances, all.get("defaultModelSelection"), &|id, model| {
                usable(id, model)
                    && (self.writes)(driver_of(instances, id))
                    && self.is_ready(id, model)
            })
        };
        // Another model of the same instance only when no other instance can.
        let found = find(&|other, _| other != id).or_else(|| find(&|_, other| other != model));
        let found = found
            .map(|found| Writer::new(instances, found))
            .transpose()?;
        let is_same = { found.as_ref() }.is_none_or(|it| it.selection.instance_id.as_str() == id);
        if !selected.enabled && is_same {
            return Err(TitleError(NO_GENERATOR.to_owned()));
        }
        Ok(found)
    }

    fn is_ready(&self, id: &str, model: &str) -> bool {
        self.provider(id).is_some_and(|it| {
            it.enabled
                && resolve_project_provider_instance_enabled(self.settings, self.project, id)
                && it.installed
                && !is_signed_out(it)
                && it.status != ServerProviderState::Error
                && it.availability.flatten() != Some(ServerProviderAvailability::Unavailable)
                && can_write(it, model)
                && exhausted_usage_window(it, self.now, model).is_none()
        })
    }
}

fn has_own_model(instance: &Value, model: &Value) -> bool {
    let custom = instance["config"]["customModels"].as_array();
    custom.into_iter().flatten().any(|own| {
        let slug = own.as_str().or_else(|| own["slug"].as_str());
        slug.is_some_and(|slug| Some(slug.trim()) == model.as_str())
    })
}

#[cfg(test)]
#[path = "writer_tests.rs"]
mod tests;
