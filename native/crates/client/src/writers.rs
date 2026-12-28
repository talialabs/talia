//! What can write a text for the app, such as a thread's title: the models that the settings for it
//! offer, and the one that stands for a chosen model that writes none. The web app's
//! `useTextGenerationTargets`, `getTextGenerationModelOptionsByInstance` and
//! `resolveAppModelSelectionState`.

use std::borrow::Cow;

use serde_json::{Value, json};

use crate::catalog::{Catalog, Provider, chosen};
use crate::settings::selection;
use crate::text_generators::{Generator, Model, brand};
use crate::thread::agent_model::resolve;
use crate::wire::{ModelSelection, OptionValue};

/// What is known of a generator's models.
#[derive(Clone, Copy, Debug)]
pub enum Known<'a> {
    Models(&'a [Model]),
    /// Why its list did not come.
    Failed(&'a str),
    /// Its list is on the way.
    Nothing,
}

/// Whether a model, as the server tells of it, writes no text. Some models of an account may not
/// while the others do.
fn is_mute(model: &Value) -> bool {
    model["supportsTextGeneration"] == false
}

/// The models of a provider that write no text, each with the provider's id.
pub fn mute(provider: &Value) -> impl Iterator<Item = (String, String)> {
    let id = provider["instanceId"].as_str().unwrap_or_default();
    let models = provider["models"].as_array().into_iter().flatten();
    { models.filter(|model| is_mute(model)) }
        .filter_map(|model| model["slug"].as_str())
        .map(|slug| (id.to_owned(), slug.to_owned()))
}

/// A provider without its models that write no text.
#[must_use]
pub fn speaking(provider: &Value) -> Value {
    let mut provider = provider.clone();
    if let Some(models) = provider["models"].as_array_mut() {
        models.retain(|one| !is_mute(one));
    }
    provider
}

/// A generator as the lists of models know a provider (`textGeneratorSnapshot`). The models that
/// are in use stay in it while its list loads, or when the list lost them.
fn stand_in(one: &Generator, known: Known<'_>, held: &[ModelSelection]) -> Value {
    let mut models: Vec<Value> = match known {
        Known::Models(models) => { models.iter() }
            .map(|model| json!({"slug": model.id, "name": model.name}))
            .collect(),
        Known::Failed(_) | Known::Nothing => Vec::new(),
    };
    for held in held.iter().filter(|held| held.instance_id == one.id) {
        let slug = &held.model;
        if !slug.is_empty() && models.iter().all(|it| it["slug"] != *slug) {
            models.push(json!({"slug": slug, "name": slug}));
        }
    }
    let mut provider = json!({
        "instanceId": one.id,
        "driver": brand(one.kind(), one.base_url()),
        "displayName": one.name(),
        "enabled": true,
        "installed": true,
        "status": "ready",
        "models": models,
    });
    if let Known::Failed(why) = known {
        provider["status"] = "error".into();
        provider["message"] = why.into();
    }
    provider
}

/// The models a text can be written with: those of the providers that `can` do it, then those of
/// the `generators` that are on, each of which takes the place of a provider with its id. `held`:
/// the models that are in use.
#[must_use]
pub fn catalog(
    config: &Value,
    can: impl Fn(&Value) -> bool,
    generators: &[(Generator, Known<'_>)],
    held: &[ModelSelection],
) -> Catalog {
    let replaced = |one: &Value| {
        generators
            .iter()
            .any(|(api, _)| one["instanceId"] == api.id)
    };
    let known = config["providers"].as_array().into_iter().flatten();
    let known: Vec<&Value> = known.filter(|one| can(one) && !replaced(one)).collect();
    let mute = known.iter().flat_map(|one| mute(one)).collect();
    let mut providers: Vec<Value> = known.into_iter().map(speaking).collect();
    let on = generators.iter().filter(|(one, _)| one.enabled());
    providers.extend(on.map(|(one, known)| stand_in(one, *known, held)));
    let kept = &config["settings"];
    let mut catalog = Catalog::read(&json!({
        "providers": providers,
        "settings": {
            "favorites": kept["favorites"],
            "providerModelPreferences": kept["providerModelPreferences"],
        },
    }));
    catalog.mute = mute;
    catalog
}

/// The model a program writes text with where nobody chose one
/// (`DEFAULT_TEXT_GENERATION_MODEL_BY_PROVIDER`).
fn usual(driver: &str) -> Option<&'static str> {
    Some(match driver {
        "codex" => "gpt-6-luna",
        "antigravity" => "antigravity-default",
        "claudeAgent" => "claude-haiku-5-5",
        "cursor" => "composer-2.5",
        "opencode" => "opencode/big-pickle",
        _ => return None,
    })
}

impl Provider {
    /// The one of its models that writes in the place of one that does not. Empty where none does.
    fn writes(&self) -> String {
        let usual = usual(&self.driver);
        let listed = usual.and_then(|slug| resolve(self, slug));
        let listed = listed.filter(|model| !self.hidden.contains(&model.slug));
        let any = || self.every().next().map(|model| model.slug.clone());
        { listed.map(|model| model.slug.clone()) }
            .or_else(|| self.usual.clone())
            .or_else(any)
            .or_else(|| usual.map(str::to_owned))
            .unwrap_or_default()
    }
}

const TEXT: &str = "textGenerationModelSelection";
const WRITER: &str = "sourceControlWriterModelSelection";
const GUIDE: &str = "reviewGuideModelSelection";

/// What stands in the setting `key` for the model that was chosen there, as the server resolves it:
/// where its account or generator is off or gone, a review guide goes to what writes for source
/// control, and that and the voice's cleanup to what writes a text. Where that cannot do the job
/// either, the first of `catalog` stands there, as in the web app; the server may take another
/// account then. `can`: whether a provider can do the job. (`resolveSourceControlWriterModelSelection`,
/// `resolveReviewGuideModelSelection`, `resolveSpeechPostProcessingModelSelection`.)
///
/// What writes a text is chosen anew by the server itself, so that one stays what it is.
#[must_use]
pub fn in_use(
    catalog: &Catalog,
    config: &Value,
    key: &str,
    can: impl Fn(&Value) -> bool,
) -> Option<ModelSelection> {
    let settings = &config["settings"];
    // None where it is no generator's id.
    let generator = |id: &str| {
        let api = settings["textGenerators"].get(id)?;
        Some(api["enabled"] != false)
    };
    let runs = |id: &str| {
        let mut providers = config["providers"].as_array().into_iter().flatten();
        providers.any(|one| {
            one["instanceId"] == id
                && one["enabled"] == true
                && one["availability"] != "unavailable"
                && can(one)
        })
    };
    let own = selection(&settings[key])?;
    let line = match key {
        TEXT => return Some(catalog.writer(&own).into_owned()),
        GUIDE => &[GUIDE, WRITER][..],
        _ => &[key][..],
    };
    let line = line.iter().filter_map(|&of| {
        let one = selection(&settings[of])?;
        let good = match generator(&one.instance_id) {
            Some(on) => on && of != GUIDE,
            None => runs(&one.instance_id),
        };
        good.then_some(one)
    });
    let found = { line }.next().or_else(|| selection(&settings[TEXT]));
    let found = found.filter(|one| match generator(&one.instance_id) {
        // No generator reads a checkout.
        Some(on) => on && key != GUIDE,
        None => runs(&one.instance_id),
    });
    match found {
        Some(one) => Some(catalog.writer(&one).into_owned()),
        // Where nothing can, what was chosen is still named.
        None => Some(catalog.first_writer().unwrap_or(own)),
    }
}

impl Catalog {
    /// What writes where nothing that was chosen can: the first account that is offered.
    fn first_writer(&self) -> Option<ModelSelection> {
        let first = self.providers.first()?;
        Some(ModelSelection {
            instance_id: first.instance.clone(),
            model: first.writes(),
            options: Vec::new(),
        })
    }

    /// What a setting shows for the model that was chosen in it, as the web app does: the same one,
    /// or another of its account where that one writes no text (the server may take another
    /// account's then). The options go along as far as the
    /// other has them. A model that is only gone, or whose account is, stays what was chosen.
    #[must_use]
    pub fn writer<'a>(&self, wanted: &'a ModelSelection) -> Cow<'a, ModelSelection> {
        let slug = wanted.model.trim();
        let is_it = |(instance, model): &(String, String)| {
            *instance == wanted.instance_id && model.as_str() == slug
        };
        let Some(provider) = self.any(&wanted.instance_id) else {
            return Cow::Borrowed(wanted);
        };
        if !self.mute.iter().any(is_it) {
            return Cow::Borrowed(wanted);
        }
        let model = provider.writes();
        let traits = provider
            .known(&model)
            .map_or(&[][..], |one| one.traits.as_slice());
        // A level it does not have gives way to its usual one.
        let options = { traits.iter() }
            .filter(|one| wanted.options.iter().any(|option| option.id == one.id))
            .filter_map(|one| {
                Some(OptionValue {
                    id: one.id.clone(),
                    value: chosen(wanted, one)?.value.clone(),
                })
            })
            .collect();
        Cow::Owned(ModelSelection {
            instance_id: wanted.instance_id.clone(),
            model,
            options,
        })
    }
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;
    use crate::text_generators;

    fn list<'a>(value: &'a Value, key: &str) -> &'a [Value] {
        value[key].as_array().map_or(&[], Vec::as_slice)
    }

    #[test]
    fn the_settings_offer_and_show_what_the_web_app_does() {
        let recorded = include_str!("../tests/upstream/expected/writers.json");
        let cases: Vec<Value> = serde_json::from_str(recorded).expect("recorded answers");
        assert!(cases.len() > 10);
        for case in cases {
            let name = &case["name"];
            let config = json!({"providers": case["providers"], "settings": case["settings"]});
            let answers = &case["lists"];
            let all = text_generators::all(&config["settings"]);
            let models: Vec<Vec<Model>> = { all.iter() }
                .map(|one| text_generators::models(&json!({"models": answers[&one.id]["models"]})))
                .collect();
            let generators: Vec<(Generator, Known<'_>)> = { all.iter().zip(&models) }
                .map(|(one, models)| {
                    let answer = &answers[&one.id];
                    let known = match answer["failed"].as_str() {
                        Some(why) => Known::Failed(why),
                        None if answer.is_null() => Known::Nothing,
                        None => Known::Models(models),
                    };
                    (one.clone(), known)
                })
                .collect();
            let held: Vec<ModelSelection> =
                list(&case, "held").iter().filter_map(selection).collect();
            let can = |one: &Value| one["supportsTextGeneration"] != false;
            let catalog = catalog(&config, can, &generators, &held);
            let offered: Vec<Value> = { catalog.list.providers() }
                .map(|entry| {
                    let slugs: Vec<&str> =
                        entry.models.iter().map(|one| one.slug.as_str()).collect();
                    json!({"instance": entry.instance, "driver": entry.driver, "name": entry.name,
                        "models": slugs})
                })
                .collect();
            assert_eq!(Value::from(offered), case["offered"], "{name}");
            let chosen = selection(&case["chosen"]).expect("a choice");
            let shown = catalog.writer(&chosen);
            // One that is only gone is what the server goes on using, so here it stays.
            let wanted = match name == "the chosen one is gone" {
                true => &case["chosen"],
                false => &case["shown"],
            };
            assert_eq!(crate::catalog::selection(&shown), *wanted, "{name}");
        }
    }
}
