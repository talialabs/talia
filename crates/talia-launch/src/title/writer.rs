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
use talia_prims::datetime::{Zone, date_parse_in};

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
    // A model API has its own switch, and no driver.
    let api = |id: &str| settings["textGenerators"].get(id);
    let enabled = |id: &str| match api(id) {
        Some(api) => api["enabled"] != false,
        None => talia_rules::resolve_project_provider_instance_enabled(typed, Some(project), id),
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

/// `fallbackTextGenerationModelSelection`.
fn fallback(
    instances: &Value,
    preferred: Option<&Value>,
    usable: &dyn Fn(&str, &str) -> bool,
) -> Option<Value> {
    let configured = instances.as_object().into_iter().flat_map(|i| i.keys());
    DEFAULT_MODELS
        .iter()
        .map(|(driver, _)| *driver)
        .chain(configured.map(String::as_str))
        .find_map(|id| {
            // A model of the user's own, chosen for new threads, comes first.
            let own = preferred
                .filter(|s| s["instanceId"] == id && has_own_model(&instances[id], &s["model"]));
            let driver = driver_of(instances, id);
            let model = DEFAULT_MODELS.iter().find(|(of, _)| *of == driver);
            let model = model.map_or("default", |(_, model)| *model);
            let default = json!({ "instanceId": id, "model": model });
            own.cloned()
                .into_iter()
                .chain([default])
                .find(|it| usable(id, it["model"].as_str().unwrap_or_default()))
        })
}

fn has_failed(provider: &ProviderSnapshot) -> bool {
    provider.status == ServerProviderState::Error
}

/// Whether nobody is signed in there.
fn is_signed_out(provider: &ProviderSnapshot) -> bool {
    provider.auth.status == ServerProviderAuthStatus::Unauthenticated
}

/// Who writes in place of an instance that is not installed or signed out, as
/// its last check found (`TextGeneration.ts`). Not yet looked at: whether the
/// account of an instance is used up, and models that write no texts.
pub(super) fn stand_in(
    settings: &ServerSettings,
    providers: &[ProviderSnapshot],
    selection: &ModelSelection,
    writes: &dyn Fn(&str) -> bool,
) -> Option<Writer> {
    let of = |id: &str| { providers.iter() }.find(|it| it.instance_id.as_str() == id);
    let rejected = selection.instance_id.as_str();
    // Only a failed check counts: before the first one nothing is installed.
    of(rejected)
        .filter(|it| it.enabled && has_failed(it) && (!it.installed || is_signed_out(it)))?;
    let all = serde_json::to_value(settings).ok()?;
    let instances = &all["providerInstances"];
    let usable = |id: &str| {
        let is_ready = |it: &ProviderSnapshot| {
            it.enabled && it.installed && !is_signed_out(it) && !has_failed(it)
        };
        id != rejected && writes(driver_of(instances, id)) && of(id).is_some_and(is_ready)
    };
    let preferred = all.get("defaultModelSelection");
    let selection = fallback(instances, preferred, &|id, _| usable(id))?;
    Writer::new(instances, selection).ok()
}

fn has_own_model(instance: &Value, model: &Value) -> bool {
    let custom = instance["config"]["customModels"].as_array();
    custom.into_iter().flatten().any(|own| {
        let slug = own.as_str().or_else(|| own["slug"].as_str());
        slug.is_some_and(|slug| Some(slug.trim()) == model.as_str())
    })
}

/// The drivers that can be held to reading a checkout while they write
/// (`investigatesCheckout`).
const INVESTIGATORS: [&str; 2] = ["claudeAgent", "codex"];
const NONE_INVESTIGATES: &str = "Review guides need a coding agent that can read the checkout. None is ready. Pick Codex or Claude as the review guide model in Settings → Source control & issues.";

/// Whether an instance writes with a key of the user's own instead of an agent.
fn is_text_generator(settings: &Value, id: &str) -> bool {
    settings["textGenerators"].get(id).is_some()
}

/// The model set for review guides of `project`, else the one that writes for
/// source control (`resolveReviewGuideModelSelection`).
pub(crate) fn guide_model(
    typed: &ServerSettings,
    settings: &Value,
    providers: &[ProviderSnapshot],
    project: &str,
    writes: &dyn Fn(&str) -> bool,
) -> Result<ModelSelection, TitleError> {
    const KEY: &str = "reviewGuideModelSelection";
    let enabled =
        |id: &str| talia_rules::resolve_project_provider_instance_enabled(typed, Some(project), id);
    let set = settings["projectSettingsOverrides"][project].get(KEY);
    let set = set.filter(|set| set.is_null() || set["instanceId"].as_str().is_some_and(enabled));
    let listed = |id: &str| {
        providers.iter().any(|it| {
            it.instance_id.as_str() == id
                && it.enabled
                && is_available(it)
                && writes_texts(it)
                && it.investigates_checkout != Some(Some(false))
        })
    };
    let own = set.or_else(|| settings.get(KEY)).filter(|own| {
        let id = own["instanceId"].as_str();
        id.is_some_and(|id| !is_text_generator(settings, id) && enabled(id) && listed(id))
    });
    let writer = match own {
        Some(own) => Writer::new(&settings["providerInstances"], own.clone()),
        None => {
            let key = Some("sourceControlWriterModelSelection");
            choose(typed, settings, project, key, writes)
        }
    };
    Ok(writer?.selection)
}

fn is_available(provider: &ProviderSnapshot) -> bool {
    provider.availability != Some(Some(ServerProviderAvailability::Unavailable))
}

fn writes_texts(provider: &ProviderSnapshot) -> bool {
    provider.supports_text_generation != Some(Some(false))
}

/// Whether `model` of a provider writes texts, as far as its check listed it.
fn model_writes(provider: &Value, model: &str) -> bool {
    let models = provider["models"].as_array().into_iter().flatten();
    let listed = { models }.find(|it| it["slug"] == model);
    listed.is_none_or(|it| it["supportsTextGeneration"] != false)
}

/// Whether an allowance that covers `model` is used up at `now`
/// (`exhaustedUsageWindow`).
fn is_spent(provider: &Value, model: &str, now: i64) -> bool {
    let windows = provider["usageLimits"]["windows"].as_array();
    let windows: Vec<&Value> = windows.into_iter().flatten().collect();
    let id = |window: &Value| window["id"].as_str().unwrap_or_default().to_owned();
    let has = |ids: [&str; 2]| windows.iter().any(|it| ids.contains(&id(it).as_str()));
    // An allowance that only counts where the rolling ones are not listed.
    let beside = match provider["driver"].as_str() {
        Some("codex") if has(["primary", "secondary"]) => Some("individual"),
        Some("claudeAgent") if has(["five_hour", "seven_day"]) => Some("monthly_spend"),
        _ => None,
    };
    let names = |listed: &Value, wanted: &str| {
        let listed = listed.as_array();
        listed.is_none_or(|listed| listed.iter().any(|it| it == wanted))
    };
    let vendor = model.split('/').next().unwrap_or_default();
    windows.iter().any(|window| {
        let resets = window["resetsAt"].as_str();
        let resets = resets.and_then(|at| date_parse_in(at, &Zone::utc()));
        beside != Some(id(window).as_str())
            && window["usedPercent"].as_f64().unwrap_or_default() >= 100.0
            && names(&window["modelIds"], model)
            && names(&window["providerIds"], vendor)
            && resets.is_none_or(|resets| resets > now)
    })
}

/// Who writes a guide when `selection` is what is set (`TextGeneration.ts`, for
/// `generateReviewGuide`): another agent, or another model, for one that cannot
/// or whose allowance is used up.
pub(crate) fn guide_writer(
    typed: &ServerSettings,
    settings: &Value,
    providers: &[ProviderSnapshot],
    project: &str,
    selection: &ModelSelection,
    now: i64,
) -> Result<Writer, TitleError> {
    let instances = &settings["providerInstances"];
    let rejected = selection.instance_id.as_str();
    let of = |id: &str| providers.iter().find(|it| it.instance_id.as_str() == id);
    let listed = |it: &ProviderSnapshot| serde_json::to_value(it).unwrap_or_default();
    let selection =
        serde_json::to_value(selection).map_err(|error| TitleError(error.to_string()))?;
    let asked = selection["model"].as_str().unwrap_or_default();
    let investigates = |id: &str| INVESTIGATORS.contains(&driver_of(instances, id));
    let selected = of(rejected);
    let disabled = selected.is_some_and(|it| !it.enabled);
    // A guide reaches an agent that cannot read only through a fallback.
    let cannot =
        is_text_generator(settings, rejected) || (selected.is_some() && !investigates(rejected));
    let unusable = cannot
        || disabled
        || selected.is_some_and(|it| {
            !writes_texts(it)
                || !model_writes(&listed(it), asked)
                || (has_failed(it) && (!it.installed || is_signed_out(it)))
        });
    let spent = selected.is_some_and(|it| is_spent(&listed(it), asked, now));
    let ready = |id: &str, model: &str| {
        investigates(id)
            && talia_rules::resolve_project_provider_instance_enabled(typed, Some(project), id)
            && of(id).is_some_and(|it| {
                let listed = listed(it);
                it.enabled
                    && it.installed
                    && !is_signed_out(it)
                    && !has_failed(it)
                    && is_available(it)
                    && writes_texts(it)
                    && model_writes(&listed, model)
                    && !is_spent(&listed, model, now)
            })
    };
    let preferred = settings.get("defaultModelSelection");
    // Another instance first; the rejected one's other models only when none
    // will do.
    let stand_in = (unusable || spent)
        .then(|| {
            fallback(instances, preferred, &|id, model| {
                id != rejected && ready(id, model)
            })
            .or_else(|| {
                fallback(instances, preferred, &|id, model| {
                    id == rejected && model != asked && ready(id, model)
                })
            })
        })
        .flatten();
    let same = stand_in
        .as_ref()
        .is_none_or(|it| it["instanceId"] == rejected);
    if same && cannot {
        return Err(TitleError(NONE_INVESTIGATES.to_owned()));
    }
    if same && disabled {
        return Err(TitleError(NO_GENERATOR.to_owned()));
    }
    Writer::new(instances, stand_in.unwrap_or(selection))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Who writes a guide when Codex is chosen for it, in this state, beside a
    /// Claude that is ready.
    fn guide_of(codex: Value) -> Option<(String, String)> {
        let typed = serde_json::from_value(json!({})).unwrap();
        let settings = json!({ "providerInstances": {} });
        let claude = provider("claudeAgent", json!({}));
        let selection = json!({ "instanceId": "codex", "model": "gpt-6-luna" });
        let selection = serde_json::from_value(selection).unwrap();
        let providers = [provider("codex", codex), claude];
        // 2026-01-01T00:00:00Z.
        let now = 1_767_225_600_000;
        let writer = guide_writer(&typed, &settings, &providers, "p", &selection, now);
        let writer = writer.ok()?;
        let chosen = serde_json::to_value(&writer.selection).unwrap();
        let text = |key: &str| chosen[key].as_str().unwrap().to_owned();
        Some((text("instanceId"), text("model")))
    }

    #[test]
    fn another_agent_writes_a_guide_for_a_used_up_or_unfit_one() {
        let codex = Some(("codex".to_owned(), "gpt-6-luna".to_owned()));
        let claude = Some(("claudeAgent".to_owned(), "claude-haiku-5-5".to_owned()));
        let used = |percent: u64, resets: &str, models: Value| {
            let mut window = json!({
                "id": "primary", "kind": "session", "label": "Session",
                "usedPercent": percent, "resetsAt": resets,
            });
            if !models.is_null() {
                window["modelIds"] = models;
            }
            let checked = "2026-01-01T00:00:00.000Z";
            json!({ "usageLimits": { "checkedAt": checked, "windows": [window] } })
        };
        let later = "2026-01-02T00:00:00.000Z";
        let earlier = "2025-12-31T00:00:00.000Z";
        assert_eq!(guide_of(used(100, later, Value::Null)), claude);
        assert_eq!(guide_of(used(99, later, Value::Null)), codex);
        assert_eq!(guide_of(used(100, earlier, Value::Null)), codex);
        assert_eq!(guide_of(used(100, later, json!(["another"]))), codex);
        let writes_none = json!({
            "models": [{
                "slug": "gpt-6-luna", "name": "Luna", "isCustom": false, "capabilities": null,
                "supportsTextGeneration": false,
            }],
        });
        assert_eq!(guide_of(writes_none), claude);
    }

    fn provider(id: &str, more: Value) -> ProviderSnapshot {
        let mut provider = json!({
            "instanceId": id, "driver": id, "enabled": true, "installed": true, "version": null,
            "status": "ready", "auth": { "status": "authenticated" },
            "checkedAt": "2026-01-01T00:00:00.000Z",
            "models": [], "slashCommands": [], "skills": [],
        });
        let fields = provider.as_object_mut().unwrap();
        fields.extend(more.as_object().unwrap().clone());
        serde_json::from_value(provider).unwrap()
    }

    /// Who writes when Codex, which does by default, is in this state.
    fn instead_of(codex: Value) -> Option<String> {
        let settings = serde_json::from_value(json!({})).unwrap();
        let claude = provider("claudeAgent", json!({}));
        let selection = json!({ "instanceId": "codex", "model": "gpt-6-luna" });
        let selection = serde_json::from_value(selection).unwrap();
        let providers = [provider("codex", codex), claude];
        stand_in(&settings, &providers, &selection, &|_| true)
            .map(|writer| writer.selection.instance_id.as_str().to_owned())
    }

    #[test]
    fn another_agent_writes_for_one_that_cannot() {
        let claude = Some("claudeAgent".to_owned());
        let gone = json!({ "installed": false, "status": "error" });
        assert_eq!(instead_of(gone), claude);
        let out = json!({ "auth": { "status": "unauthenticated" }, "status": "error" });
        assert_eq!(instead_of(out), claude);
        // Not checked yet, and an error that says nothing about either.
        let unknown = json!({ "installed": false, "status": "warning" });
        assert_eq!(instead_of(unknown), None);
        assert_eq!(instead_of(json!({ "status": "error" })), None);
        assert_eq!(instead_of(json!({})), None);
    }
}
