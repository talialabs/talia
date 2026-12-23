//! What a message can be run with: the providers of `server.getConfig` with their models and each
//! model's options, the access modes, and a project's branches.

use std::borrow::Cow;

use serde_json::{Map, Value, json};

use crate::model_list::ModelList;
use crate::model_names;
use crate::wire::ModelSelection;

/// The access modes in the web app's order, with its words for them.
pub const MODES: [(&str, &str); 4] = [
    ("approval-required", "Supervised"),
    ("auto-accept-edits", "Auto-accept edits"),
    ("auto", "Auto"),
    ("full-access", "Full access"),
];

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Catalog {
    pub providers: Vec<Provider>,
    /// What the model list shows: every provider and model, older ones too.
    pub list: ModelList,
    /// Those left out of `providers`, which a thread may still be on.
    left_out: Vec<Provider>,
    /// The instances that are turned off or unavailable.
    locked: Vec<String>,
}

/// What the model button says of a selection, and the model whose options stand beside it.
pub struct Shown<'a> {
    pub words: Cow<'a, str>,
    pub model: Option<&'a Model>,
}

/// The programs that find their models while they run (`RUNTIME_MODEL_CATALOG_DRIVERS`).
const RUNTIME: [&str; 6] = [
    "codex",
    "opencode",
    "antigravity",
    "cursor",
    "pi",
    "acpRegistry",
];

#[derive(Clone, Debug, PartialEq)]
pub struct Provider {
    pub instance: String,
    pub name: String,
    /// The program behind it.
    pub driver: String,
    /// Its name where its models need it to be told from another account's
    /// (`shouldShowInstanceBadge`).
    pub badge: Option<String>,
    pub models: Vec<Model>,
    /// Those the lists no longer offer, which a subagent may have run on.
    pub legacy: Vec<Model>,
    /// The access modes it takes.
    pub modes: Vec<&'static str>,
    /// Its commands and skills.
    pub provided: crate::places::Provided,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Model {
    pub slug: String,
    pub name: String,
    /// What stands on the button.
    pub short: String,
    /// Other names it goes by.
    pub aliases: Vec<String>,
    /// Its effort and the like.
    pub traits: Vec<Trait>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Trait {
    pub id: String,
    pub label: String,
    pub choices: Vec<Choice>,
    /// One of several, not a switch.
    pub select: bool,
    /// It says how hard the model thinks.
    pub reasoning: bool,
    /// For the model's reasoning control, the values the effort keys step through; else empty.
    pub steps: Vec<Value>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Choice {
    /// A text, or for a switch true or false.
    pub value: Value,
    pub label: String,
    pub is_default: bool,
}

/// A branch of the thread's folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Branch {
    pub name: String,
    pub current: bool,
    /// It is checked out in another folder, so this one cannot switch to it.
    pub taken: bool,
}

fn text(value: &Value, key: &str) -> String {
    value[key].as_str().unwrap_or_default().to_owned()
}

fn list<'a>(value: &'a Value, key: &str) -> &'a [Value] {
    value[key].as_array().map_or(&[], Vec::as_slice)
}

impl Catalog {
    /// Reads the answer of `server.getConfig`. A provider that is off or has no model is left out.
    #[must_use]
    pub fn read(config: &Value) -> Self {
        let off = |one: &Value| one["enabled"] == json!(false) || one["installed"] == json!(false);
        let (mut providers, mut left_out, mut locked) = (Vec::new(), Vec::new(), Vec::new());
        for provider in list(config, "providers") {
            let instance = text(provider, "instanceId");
            let driver = text(provider, "driver");
            let read = |legacy: bool| -> Vec<Model> {
                list(provider, "models")
                    .iter()
                    .filter(|model| (model["isLegacy"] == json!(true)) == legacy)
                    .map(|one| model(&driver, one))
                    .collect()
            };
            let models = read(false);
            let takes: Vec<&str> = list(provider, "supportedRuntimeModes")
                .iter()
                .filter_map(Value::as_str)
                .collect();
            let modes = MODES.iter().map(|(mode, _)| *mode);
            let modes = modes.filter(|mode| takes.is_empty() || takes.contains(mode));
            let name = match text(provider, "displayName") {
                name if name.is_empty() => instance.clone(),
                name => name,
            };
            let legacy = read(true);
            if provider["enabled"] == json!(false) || provider["availability"] == "unavailable" {
                locked.push(instance.clone());
            }
            let offered = !off(provider) && !models.is_empty();
            let one = Provider {
                badge: badge(config, provider),
                legacy,
                instance,
                driver,
                name,
                models,
                modes: modes.collect(),
                provided: crate::places::provided(provider),
            };
            let into = if offered {
                &mut providers
            } else {
                &mut left_out
            };
            into.push(one);
        }
        Self {
            providers,
            list: ModelList::read(config),
            left_out,
            locked,
        }
    }

    #[must_use]
    pub fn provider(&self, instance: &str) -> Option<&Provider> {
        self.providers.iter().find(|one| one.instance == instance)
    }

    #[must_use]
    pub fn model(&self, selection: &ModelSelection) -> Option<&Model> {
        let provider = self.provider(&selection.instance_id)?;
        provider
            .models
            .iter()
            .find(|one| one.slug == selection.model)
    }

    /// The model button's words (`ProviderModelPicker`), also for a provider that is not offered
    /// and for a model in no list. Where the web app would put a list's default in the place of
    /// such a model, this names the thread's, which is what gets sent.
    #[must_use]
    pub fn shown<'a>(&'a self, selection: &ModelSelection) -> Shown<'a> {
        let (instance, slug) = (&selection.instance_id, selection.model.trim());
        let mut every = self.providers.iter().chain(&self.left_out);
        let provider = every.find(|one| one.instance == *instance);
        if let Some(model) = provider.and_then(|one| one.called(slug)) {
            return Shown {
                words: Cow::Borrowed(&model.short),
                model: Some(model),
            };
        }
        let driver = provider.map_or("", |one| one.driver.as_str());
        let locked = self.locked.contains(instance);
        let words = if slug.is_empty() || (driver, slug) == ("antigravity", "antigravity-default") {
            "Choose model".to_owned()
        } else if (driver, slug) == ("acpRegistry", "default") {
            let first = provider.filter(|_| !locked);
            let first = first.and_then(|one| one.models.first());
            first.map_or_else(|| slug.to_owned(), |model| model.short.clone())
        } else if RUNTIME.contains(&driver) || locked {
            model_names::button(driver, slug, "", "")
        } else {
            model_names::from_slug(slug)
        };
        Shown {
            words: Cow::Owned(words),
            model: None,
        }
    }
}

/// `shouldShowInstanceBadge`: an account with a colour, or one of several of the same program.
fn badge(config: &Value, provider: &Value) -> Option<String> {
    told_apart(config, provider).then(|| {
        crate::usage::login_name(
            &text(provider, "instanceId"),
            &text(provider, "driver"),
            &text(provider, "displayName"),
        )
    })
}

/// Whether a provider's sign needs its badge (`shouldShowInstanceBadge`): it has a colour, or
/// another instance has the same logo.
pub(crate) fn told_apart(config: &Value, provider: &Value) -> bool {
    let on = |one: &Value| one["enabled"] != json!(false);
    let kin = |one: &&Value| {
        one["driver"] == provider["driver"]
            && (!on(provider) || on(one))
            && (provider["driver"] != "acpRegistry"
                || one["acpRegistryAgentId"] == provider["acpRegistryAgentId"])
    };
    let coloured = provider["accentColor"].as_str();
    let coloured = coloured.and_then(crate::providers::accent).is_some();
    coloured || list(config, "providers").iter().filter(kin).count() > 1
}

fn model(driver: &str, model: &Value) -> Model {
    let descriptors = list(&model["capabilities"], "optionDescriptors");
    let traits = descriptors.iter().filter_map(|descriptor| {
        let choices: Vec<Choice> = match descriptor["type"].as_str()? {
            "select" => list(descriptor, "options")
                .iter()
                .map(|option| Choice {
                    value: option["id"].clone(),
                    label: text(option, "label"),
                    is_default: option["isDefault"] == json!(true),
                })
                .collect(),
            "boolean" => {
                let on = descriptor["currentValue"] == json!(true);
                [(true, "On"), (false, "Off")]
                    .map(|(value, label)| Choice {
                        value: value.into(),
                        label: label.to_owned(),
                        is_default: value == on,
                    })
                    .into()
            }
            _ => return None,
        };
        let id = text(descriptor, "id");
        (!choices.is_empty()).then(|| Trait {
            select: descriptor["type"] == json!("select"),
            reasoning: descriptor["role"] == json!("reasoning"),
            steps: steps(descriptor, &id, &choices),
            id,
            label: text(descriptor, "label"),
            choices,
        })
    });
    Model {
        slug: text(model, "slug"),
        name: text(model, "name"),
        short: model_names::button(
            driver,
            &text(model, "name"),
            &text(model, "shortName"),
            &text(model, "subProvider"),
        ),
        aliases: list(model, "aliases")
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect(),
        traits: traits.collect(),
    }
}

impl Provider {
    /// Its models, those the lists no longer offer among them.
    pub fn every(&self) -> impl Iterator<Item = &Model> {
        self.models.iter().chain(&self.legacy)
    }

    /// The model a thread means: by its slug, its name or another of its names
    /// (`resolveSelectableModel`).
    fn called(&self, slug: &str) -> Option<&Model> {
        let same = |one: &str| one.eq_ignore_ascii_case(slug);
        self.known(slug)
            .or_else(|| self.every().find(|model| same(&model.name)))
            .or_else(|| {
                self.every()
                    .find(|model| model.aliases.iter().any(|one| same(one)))
            })
    }

    /// The model with this slug.
    #[must_use]
    pub fn known(&self, slug: &str) -> Option<&Model> {
        self.every().find(|model| model.slug == slug)
    }
}

/// `REASONING_EFFORT_OPTION_IDS`.
const REASONING: &[&str] = &[
    "reasoningEffort",
    "effort",
    "reasoning",
    "variant",
    "reasoning_effort",
    "thinking_level",
    "thought_level",
    "thinking",
];

/// The levels of a reasoning control that can be picked (`isReasoningSelect`,
/// `selectableProviderOptionChoices`): none for another option, or with fewer than two.
fn steps(descriptor: &Value, id: &str, choices: &[Choice]) -> Vec<Value> {
    let reasoning = descriptor["role"] == "reasoning" || REASONING.contains(&id);
    if descriptor["type"] != "select" || !reasoning {
        return Vec::new();
    }
    let injected = list(descriptor, "promptInjectedValues");
    let steps: Vec<Value> = choices
        .iter()
        .map(|choice| choice.value.clone())
        .filter(|value| !injected.contains(value))
        .collect();
    if steps.len() < 2 { Vec::new() } else { steps }
}

/// Levels that keep their names beside bars: above the scale, or leaving the level to the agent
/// (`NAMED_LEVELS` of `EffortGlyph.tsx`).
const NAMED: &[&str] = &[
    "ultracode",
    "max",
    "default",
    "auto",
    "t3:default",
    "ultra",
    "persistent",
];

/// How many bars a reasoning level is drawn as, and how many of them are filled
/// (`resolveEffortGlyph`); none where its name is said instead.
#[must_use]
pub fn bars(one: &Trait, current: &Value) -> Option<(usize, usize)> {
    let named = |value: &Value| value.as_str().is_some_and(|value| NAMED.contains(&value));
    // `steps` already leaves out the levels put into the prompt.
    let mut levels: Vec<&Value> = one.steps.iter().filter(|value| !named(value)).collect();
    // More than seven no longer fit the height in whole pixels.
    if !(2..=7).contains(&levels.len()) {
        return None;
    }
    let off = |value: &Value| matches!(value.as_str(), Some("off" | "none"));
    // An off level last says the list runs from high to low.
    if levels.last().is_some_and(|value| off(value)) {
        levels.reverse();
    }
    let none = usize::from(off(levels[0]));
    let at = levels.iter().position(|value| *value == current)?;
    Some((levels.len() - none, at + 1 - none))
}

/// The level above the chosen one, or below with `down`, going round (`getReasoningTraitStep`).
#[must_use]
pub fn step(selection: &ModelSelection, one: &Trait, down: bool) -> Option<Value> {
    let current = &chosen(selection, one)?.value;
    let mut ordered: Vec<&Value> = one.choices.iter().map(|choice| &choice.value).collect();
    if down {
        ordered.reverse();
    }
    let at = ordered.iter().position(|value| *value == current)?;
    let after = ordered[at + 1..].iter().chain(&ordered[..at]);
    after
        .copied()
        .find(|value| one.steps.contains(value))
        .cloned()
}

/// The value a trait has: what the selection says, or its default.
#[must_use]
pub fn chosen<'a>(selection: &'a ModelSelection, one: &'a Trait) -> Option<&'a Choice> {
    let set = selection.options.iter().find(|option| option.id == one.id);
    set.and_then(|option| {
        one.choices
            .iter()
            .find(|choice| choice.value == option.value)
    })
    .or_else(|| one.choices.iter().find(|choice| choice.is_default))
}

/// The selection with one trait set.
pub fn set(selection: &mut ModelSelection, id: &str, value: Value) {
    selection.options.retain(|option| option.id != id);
    selection.options.push(crate::wire::OptionValue {
        id: id.to_owned(),
        value,
    });
}

/// The selection as a command carries it.
#[must_use]
pub fn selection(selection: &ModelSelection) -> Value {
    let mut value = Map::new();
    value.insert("instanceId".into(), selection.instance_id.clone().into());
    value.insert("model".into(), selection.model.clone().into());
    if !selection.options.is_empty() {
        let options = selection.options.iter();
        let options: Vec<Value> = options
            .map(|option| json!({"id": option.id, "value": option.value}))
            .collect();
        value.insert("options".into(), options.into());
    }
    value.into()
}

/// Reads the answer of `vcs.listRefs`: the local branches, the current one first.
#[must_use]
pub fn branches(answer: &Value) -> Vec<Branch> {
    let refs = list(answer, "refs").iter();
    let mut branches: Vec<Branch> = refs
        .filter(|one| one["isRemote"] != json!(true))
        .map(|one| Branch {
            name: text(one, "name"),
            current: one["current"] == json!(true),
            taken: one["current"] != json!(true) && one["worktreePath"].is_string(),
        })
        .collect();
    branches.sort_by_key(|branch| !branch.current);
    branches
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn models_and_their_options_are_read() {
        let config = json!({"providers": [
            {"instanceId": "codex", "enabled": false, "models": [{"slug": "a", "name": "A"}]},
            {"instanceId": "claudeAgent", "displayName": "Claude", "enabled": true,
             "supportedRuntimeModes": ["full-access", "approval-required"],
             "models": [
                {"slug": "old", "name": "Old", "isLegacy": true},
                {"slug": "opus", "name": "Opus", "capabilities": {"optionDescriptors": [
                    {"id": "effort", "label": "Effort", "type": "select", "options": [
                        {"id": "low", "label": "Low"},
                        {"id": "high", "label": "High", "isDefault": true}]},
                    {"id": "fastMode", "label": "Fast mode", "type": "boolean"}]}}]}
        ]});
        let catalog = Catalog::read(&config);
        assert_eq!(catalog.providers.len(), 1);
        let provider = &catalog.providers[0];
        assert_eq!(provider.modes, ["approval-required", "full-access"]);
        assert_eq!(provider.models.len(), 1);
        let mut picked = ModelSelection {
            instance_id: "claudeAgent".into(),
            model: "opus".into(),
            options: Vec::new(),
        };
        let effort = &catalog.model(&picked).expect("a model").traits[0].clone();
        assert_eq!(
            chosen(&picked, effort).map(|one| one.label.as_str()),
            Some("High")
        );
        set(&mut picked, "effort", json!("low"));
        assert_eq!(
            chosen(&picked, effort).map(|one| one.label.as_str()),
            Some("Low")
        );
        assert_eq!(
            selection(&picked),
            json!({"instanceId": "claudeAgent", "model": "opus",
                   "options": [{"id": "effort", "value": "low"}]})
        );
    }

    #[test]
    fn an_effort_is_drawn_as_the_web_app_draws_it() {
        let cases: Value =
            serde_json::from_str(include_str!("../tests/upstream/expected/effort_bars.json"))
                .expect("the recorded answers");
        for case in cases.as_array().expect("cases") {
            let options: Vec<Value> = list(case, "ids")
                .iter()
                .map(|id| json!({"id": id, "label": id}))
                .collect();
            let read = model(
                "codex",
                &json!({"capabilities": {"optionDescriptors": [
                    {"id": "effort", "label": "Effort", "type": "select", "options": options,
                     "promptInjectedValues": case["injected"]}]}}),
            );
            let found = bars(&read.traits[0], &case["current"]).map(|(a, b)| json!([a, b]));
            assert_eq!(found.unwrap_or(Value::Null), case["bars"], "{case}");
        }
    }
}
