//! What a message can be run with: the providers of `server.getConfig` with their models and each
//! model's options, the access modes, and a project's branches.

use std::borrow::Cow;

use serde_json::{Map, Value, json};

use crate::model_list::ModelList;
use crate::model_names;
use crate::thread::agent_model::resolve;
use crate::threads::{Ref, Refs};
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
    /// The models that were left out as they write no text, each with its instance.
    pub(crate) mute: Vec<(String, String)>,
}

/// What the model button says of a selection, and the model whose options stand beside it.
pub struct Shown<'a> {
    pub words: Cow<'a, str>,
    pub model: Option<&'a Model>,
    /// The program finds its models while it runs, and does not have this one now
    /// (`appendUnavailableDynamicModelSelection`).
    pub unavailable: bool,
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
    /// The models a person has hidden, which are for no new choice.
    pub(crate) hidden: Vec<String>,
    /// The model taken where the wanted one is in no list: the default, else the first shown.
    pub(crate) usual: Option<String>,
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
    /// What a list stands at while nothing is chosen, where the server says it.
    pub current: Option<Value>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Choice {
    /// A text, or for a switch true or false.
    pub value: Value,
    pub label: String,
    pub is_default: bool,
    /// A level that works by a word in the prompt, such as Ultrathink: no list offers it
    /// (`promptInjectedValues`).
    pub typed: bool,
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
            let (hidden, usual) = preferred(config, provider, &instance);
            let one = Provider {
                hidden,
                usual,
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
            mute: Vec::new(),
        }
    }

    /// Only the providers that `keep` says yes to: those a job can be given to.
    #[must_use]
    pub fn only(mut self, keep: impl Fn(&str) -> bool) -> Self {
        self.providers.retain(|one| keep(&one.instance));
        self.left_out.retain(|one| keep(&one.instance));
        self.list.keep(keep);
        self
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

    /// Any provider the server tells of, also one that is not offered.
    pub(crate) fn any(&self, instance: &str) -> Option<&Provider> {
        let mut every = self.providers.iter().chain(&self.left_out);
        every.find(|one| one.instance == instance)
    }

    /// The model a message goes to when `selection` is chosen
    /// (`resolveAppModelSelectionForInstance`): the listed one it names, else the provider's
    /// usual one, with the options of the one that is gone, as far as it has them
    /// (`deriveEffectiveComposerModelState`). A program that finds its
    /// models while it runs may miss one for a while, so there it stays; and a provider that is
    /// off, or has no list yet, replaces nothing. `own`: it is what a started thread runs on, which
    /// stays also when a person has hidden it since.
    #[must_use]
    pub fn taken<'a>(&self, selection: &'a ModelSelection, own: bool) -> Cow<'a, ModelSelection> {
        let slug = selection.model.trim();
        let locked = self.locked.contains(&selection.instance_id);
        let provider = self.any(&selection.instance_id);
        let Some(provider) = provider.filter(|_| !locked && !slug.is_empty()) else {
            return Cow::Borrowed(selection);
        };
        let hides = |slug: &str| provider.hidden.iter().any(|one| one == slug);
        let found = resolve(provider, slug);
        if let Some(model) = found
            && (own && model.slug == slug || !hides(&model.slug))
        {
            if model.slug == selection.model {
                return Cow::Borrowed(selection);
            }
            return Cow::Owned(ModelSelection {
                model: model.slug.clone(),
                ..selection.clone()
            });
        }
        let driver = provider.driver.as_str();
        let stays = found.is_none()
            && RUNTIME.contains(&driver)
            && !hides(slug)
            && !matches!(
                (driver, slug),
                ("antigravity", "antigravity-default") | ("acpRegistry", "default")
            );
        match &provider.usual {
            Some(usual) if !stays => Cow::Owned(ModelSelection {
                model: usual.clone(),
                ..selection.clone()
            }),
            _ => Cow::Borrowed(selection),
        }
    }

    /// The same where another account takes the place of the one it names: the same model if that
    /// one lists it, else its usual one. The options are of the model and of the account that is
    /// still told of, so they go along only with the same model of one that is turned off
    /// (`deriveEffectiveComposerModelState`). None where that account has no model.
    #[must_use]
    pub fn moved(&self, selection: &ModelSelection, instance: &str) -> Option<ModelSelection> {
        let to = self.any(instance)?;
        let found = resolve(to, selection.model.trim());
        let found = found.filter(|model| !to.hidden.contains(&model.slug));
        let same = found.is_some() && self.of_one_program(&selection.instance_id, instance);
        Some(ModelSelection {
            instance_id: instance.to_owned(),
            model: found
                .map(|model| &model.slug)
                .or(to.usual.as_ref())?
                .clone(),
            options: if same {
                selection.options.clone()
            } else {
                Vec::new()
            },
        })
    }

    /// Whether the server tells of both accounts, and they are of the same program.
    #[must_use]
    pub fn of_one_program(&self, one: &str, other: &str) -> bool {
        let driver = |instance: &str| self.any(instance).map(|one| &one.driver);
        driver(one).is_some() && driver(one) == driver(other)
    }

    /// Whether a new thread can start here on the model this selection names, and on no other in
    /// its place: the account is offered, and lists the model.
    #[must_use]
    pub fn has(&self, selection: &ModelSelection) -> bool {
        let slug = selection.model.trim();
        let Some(provider) = self.provider(&selection.instance_id) else {
            return false;
        };
        match resolve(provider, slug) {
            Some(model) => self.taken(selection, false).model == model.slug,
            // These follow the session's own model and are in no list.
            None => matches!(
                (provider.driver.as_str(), slug),
                ("antigravity", "antigravity-default") | ("acpRegistry", "default")
            ),
        }
    }

    /// The model button's words (`ProviderModelPicker`), also for a provider that is not offered
    /// and for a model in no list. What stands in the place of a model that is gone is
    /// [`Self::taken`]'s to say, before this.
    #[must_use]
    pub fn shown<'a>(&'a self, selection: &ModelSelection) -> Shown<'a> {
        let (instance, slug) = (&selection.instance_id, selection.model.trim());
        let provider = self.any(instance);
        if let Some(model) = provider.and_then(|one| one.called(slug)) {
            return Shown {
                words: Cow::Borrowed(&model.short),
                model: Some(model),
                unavailable: false,
            };
        }
        let driver = provider.map_or("", |one| one.driver.as_str());
        let follows = matches!(
            (driver, slug),
            ("antigravity", "antigravity-default") | ("acpRegistry", "default")
        );
        let hides = |one: &Provider| one.hidden.iter().any(|hidden| hidden == slug);
        let unavailable = RUNTIME.contains(&driver)
            && !slug.is_empty()
            && !follows
            && !provider.is_some_and(hides);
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
            unavailable,
        }
    }

    /// The options that were chosen for a model that is unavailable now, as the model's own, each
    /// with the one choice that is known of it (`buildUnavailableModelOptionDescriptors`). None
    /// where there are none, or the program keeps none.
    #[must_use]
    pub fn saved(&self, selection: &ModelSelection) -> Option<Model> {
        let shown = self.shown(selection);
        let driver = &self.any(&selection.instance_id)?.driver;
        if !shown.unavailable || driver == "antigravity" {
            return None;
        }
        let kept = { selection.options.iter() }
            .filter(|option| option.id != "agent" || option.value != "plan");
        let traits: Vec<Trait> = kept.map(saved_trait).collect();
        (!traits.is_empty()).then(|| Model {
            slug: selection.model.clone(),
            name: selection.model.clone(),
            short: shown.words.into_owned(),
            aliases: Vec::new(),
            traits,
        })
    }

    /// Whether the message field has a list of options for this selection.
    #[must_use]
    pub fn has_options(&self, selection: &ModelSelection) -> bool {
        match self.shown(selection).model {
            Some(model) => !model.traits.is_empty(),
            None => self.saved(selection).is_some(),
        }
    }
}

/// An option of which only the choice that was made is known.
fn saved_trait(option: &crate::wire::OptionValue) -> Trait {
    let value = &option.value;
    let choice = |value: Value, label: &str| Choice {
        value,
        label: label.to_owned(),
        is_default: false,
        typed: false,
    };
    let choices = match value {
        Value::Bool(_) => vec![choice(true.into(), "On"), choice(false.into(), "Off")],
        _ => vec![choice(value.clone(), value.as_str().unwrap_or_default())],
    };
    Trait {
        label: saved_label(&option.id),
        select: !value.is_boolean(),
        reasoning: false,
        steps: Vec::new(),
        current: Some(value.clone()),
        id: option.id.clone(),
        choices,
    }
}

/// The name of an option that no list tells of (`savedOptionLabel`).
fn saved_label(id: &str) -> String {
    match id {
        "agent" => return "Agent".to_owned(),
        "effort" => return "Effort".to_owned(),
        "reasoningEffort" => return "Reasoning effort".to_owned(),
        "variant" => return "Reasoning".to_owned(),
        _ => {}
    }
    let mut label = String::new();
    let mut before = None;
    for letter in id.chars() {
        let part = |one: char| one.is_ascii_lowercase() || one.is_ascii_digit();
        if letter.is_ascii_uppercase() && before.is_some_and(part) {
            label.push(' ');
        }
        match before {
            None => label.extend(letter.to_uppercase()),
            Some(_) => label.push(letter),
        }
        before = Some(letter);
    }
    label
}

/// The models a person has hidden, their own ones never among them, and the one taken where the
/// wanted one is gone (`applyInstanceModelPreferences`).
fn preferred(config: &Value, provider: &Value, instance: &str) -> (Vec<String>, Option<String>) {
    let kept = &config["settings"]["providerModelPreferences"][instance];
    let slugs = |key: &str| -> Vec<&str> {
        let all = list(kept, key).iter();
        all.filter_map(Value::as_str).collect()
    };
    let own = |slug: &str| {
        let mut models = list(provider, "models").iter();
        models.any(|one| one["slug"] == slug && one["isCustom"] == json!(true))
    };
    let mut hidden = slugs("hiddenModels");
    hidden.retain(|slug| !own(slug));
    let order = slugs("modelOrder");
    let place = |model: &Value| {
        let place = order.iter().position(|one| model["slug"] == **one);
        place.unwrap_or(usize::MAX)
    };
    let models = list(provider, "models").iter();
    let mut shown: Vec<&Value> = models
        .filter(|model| !hidden.iter().any(|one| model["slug"] == **one))
        .collect();
    shown.sort_by_key(|model| place(model));
    let default = { shown.iter() }.find(|model| model["isDefault"] == json!(true));
    let usual = default.or(shown.first()).map(|model| text(model, "slug"));
    (hidden.into_iter().map(str::to_owned).collect(), usual)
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

/// Whether the agent of this account takes a message before its turn is ready for one. Copilot
/// takes none into a turn, and ends its background agents where a turn is begun again: the server
/// refuses such a message, and only a session would say why (`Registry::capabilities`).
#[must_use]
pub fn takes_early(config: &Value, instance: &str) -> bool {
    let own = &config["settings"]["providerInstances"][instance]["config"];
    let mut providers = list(config, "providers").iter();
    let provider = providers.find(|one| one["instanceId"] == instance);
    if provider.is_none_or(|one| one["driver"] != "acpRegistry") {
        return true;
    }
    if own["source"] == "local" {
        let path = own["commandPath"].as_str().unwrap_or_default();
        let program = path.rsplit(['/', '\\']).next().unwrap_or_default();
        let names = ["copilot", "copilot.exe", "copilot.cmd"];
        return !names.iter().any(|name| program.eq_ignore_ascii_case(name));
    }
    let is_copilot = |id: &Value| *id == "github-copilot-cli";
    !provider.is_some_and(|one| is_copilot(&one["acpRegistryAgentId"]))
        && !is_copilot(&own["agentId"])
}

fn model(driver: &str, model: &Value) -> Model {
    let descriptors = list(&model["capabilities"], "optionDescriptors");
    let traits = descriptors.iter().filter_map(|descriptor| {
        let typed = list(descriptor, "promptInjectedValues");
        let choices: Vec<Choice> = match descriptor["type"].as_str()? {
            "select" => list(descriptor, "options")
                .iter()
                .map(|option| Choice {
                    value: option["id"].clone(),
                    label: text(option, "label"),
                    is_default: option["isDefault"] == json!(true),
                    typed: typed.contains(&option["id"]),
                })
                .collect(),
            "boolean" => {
                let on = descriptor["currentValue"] == json!(true);
                [(true, "On"), (false, "Off")]
                    .map(|(value, label)| Choice {
                        value: value.into(),
                        label: label.to_owned(),
                        is_default: value == on,
                        typed: false,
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
            current: { choices.iter().map(|choice| &choice.value) }
                .find(|value| **value == descriptor["currentValue"])
                .cloned(),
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

impl Trait {
    /// What a list of its choices offers (`selectableProviderOptionChoices`).
    pub fn offered(&self) -> impl Iterator<Item = &Choice> {
        self.choices.iter().filter(|choice| !choice.typed)
    }

    /// Whether it says how hard the model thinks (`isReasoningControl`).
    #[must_use]
    pub fn thinks(&self) -> bool {
        self.select && self.reasoning || REASONING.contains(&self.id.as_str())
    }
}

/// `REASONING_EFFORT_OPTION_IDS`.
pub(crate) const REASONING: &[&str] = &[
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
    let steps: Vec<Value> = choices
        .iter()
        .filter(|choice| !choice.typed)
        .map(|choice| choice.value.clone())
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
pub fn step(
    selection: &ModelSelection,
    one: &Trait,
    from: Option<&Value>,
    down: bool,
) -> Option<Value> {
    let listed = |value: &&Value| one.choices.iter().any(|choice| choice.value == **value);
    let current = match from.filter(listed) {
        Some(from) => from,
        None => &chosen(selection, one)?.value,
    };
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

/// The value a trait has: what the selection says, or what it stands at. A level of the prompt
/// that was once saved counts as the default (`resolveDescriptorChoiceValue`).
#[must_use]
pub fn chosen<'a>(selection: &'a ModelSelection, one: &'a Trait) -> Option<&'a Choice> {
    let set = selection.options.iter().find(|option| option.id == one.id);
    let of = |value: &Value| one.choices.iter().find(|choice| choice.value == *value);
    let default = || one.choices.iter().find(|choice| choice.is_default);
    match set.and_then(|option| of(&option.value)) {
        Some(choice) if choice.typed => default(),
        Some(choice) => Some(choice),
        None => one.current.as_ref().and_then(of).or_else(default),
    }
}

/// Whether two selections run the same (`draftModelPickMatchesThread`): the order of the options
/// says nothing, and Fast Mode that is off is as good as unsaid.
#[must_use]
pub fn same(one: &ModelSelection, other: &ModelSelection) -> bool {
    let said = |selection: &ModelSelection| -> Vec<crate::wire::OptionValue> {
        let off = |option: &&crate::wire::OptionValue| {
            option.id == "fastMode" && option.value == json!(false)
        };
        let all = selection.options.iter().filter(|option| !off(option));
        all.cloned().collect()
    };
    let (ours, theirs) = (said(one), said(other));
    one.instance_id == other.instance_id
        && one.model == other.model
        && ours.len() == theirs.len()
        && ours.iter().all(|option| theirs.contains(option))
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

/// Reads the answer of `vcs.listRefs`, the current branch first.
#[must_use]
pub fn branches(answer: &Value) -> Vec<Ref> {
    let mut refs = Refs::read(answer).refs;
    refs.sort_by_key(|one| !one.current);
    refs
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copilot_takes_no_message_before_its_turn() {
        let config = |id: &str, own: Value| {
            json!({
                "providers": [{"instanceId": "one", "driver": "acpRegistry",
                    "acpRegistryAgentId": id}, {"instanceId": "two", "driver": "claudeAgent"}],
                "settings": {"providerInstances": {"one": {"config": own}}},
            })
        };
        let local = |path: &str| json!({"source": "local", "commandPath": path});
        for (id, own, takes) in [
            ("github-copilot-cli", json!({}), false),
            ("", json!({"agentId": "github-copilot-cli"}), false),
            ("gemini", json!({"agentId": "gemini"}), true),
            ("", local("/opt/bin/copilot"), false),
            ("", local("C:\\tools\\Copilot.CMD"), false),
            ("", local("/opt/bin/goose"), true),
        ] {
            let config = config(id, own);
            assert_eq!(takes_early(&config, "one"), takes, "{config}");
            assert!(takes_early(&config, "two") && takes_early(&config, "none"));
        }
    }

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

    fn on(instance: &str, model: &str, options: &Value) -> ModelSelection {
        let selection = json!({"instanceId": instance, "model": model, "options": options});
        serde_json::from_value(selection).expect("a selection")
    }

    #[test]
    fn a_model_that_is_gone_is_replaced_by_one_of_the_list() {
        let models = json!([
            {"slug": "a", "name": "A"}, {"slug": "b", "name": "B", "aliases": ["bee"]},
            {"slug": "c", "name": "C"}, {"slug": "mine", "name": "Mine", "isCustom": true}]);
        let config = json!({
            "providers": [
                {"instanceId": "claude", "driver": "claudeAgent", "models": models},
                {"instanceId": "codex", "driver": "codex", "models": models},
                {"instanceId": "empty", "driver": "claudeAgent", "models": []},
                {"instanceId": "off", "driver": "claudeAgent", "enabled": false,
                 "models": models}],
            "settings": {"providerModelPreferences": {
                "claude": {"hiddenModels": ["a", "mine"], "modelOrder": ["c"]},
                "codex": {"hiddenModels": ["lost"], "modelOrder": []}}}});
        let catalog = Catalog::read(&config);
        let taken = |instance: &str, model: &str, own: bool| {
            let chosen = on(instance, model, &json!([{"id": "effort", "value": "low"}]));
            let taken = catalog.taken(&chosen, own);
            (taken.model.clone(), taken.options.len())
        };
        let is = |model: &str, options: usize| (model.to_owned(), options);
        assert_eq!(taken("claude", "b", true), is("b", 1));
        assert_eq!(taken("claude", "bee", true), is("b", 1));
        // The first in the person's order.
        assert_eq!(taken("claude", "gone", true), is("c", 1));
        // A hidden model stays where a thread runs on it, and one's own is never hidden.
        assert_eq!(taken("claude", "a", true), is("a", 1));
        assert_eq!(taken("claude", "a", false), is("c", 1));
        assert_eq!(taken("claude", "mine", false), is("mine", 1));
        // A program that finds its models while it runs may miss one for a while.
        assert_eq!(taken("codex", "gone", true), is("gone", 1));
        assert_eq!(taken("codex", "lost", true), is("a", 1));
        for instance in ["empty", "off", "unknown"] {
            assert_eq!(taken(instance, "gone", true), is("gone", 1), "{instance}");
        }
        // Another account in the place of the named one.
        let moved = |from: &str, model: &str, to: &str| {
            let chosen = on(from, model, &json!([{"id": "effort", "value": "low"}]));
            let moved = catalog.moved(&chosen, to)?;
            assert_eq!(moved.instance_id, to);
            Some((moved.model, moved.options.len()))
        };
        assert_eq!(moved("off", "bee", "claude"), Some(is("b", 1)));
        assert_eq!(moved("off", "a", "claude"), Some(is("c", 0)));
        assert_eq!(moved("unknown", "b", "claude"), Some(is("b", 0)));
        assert_eq!(moved("unknown", "gone", "codex"), Some(is("a", 0)));
        assert_eq!(moved("off", "b", "codex"), Some(is("b", 0)));
        assert_eq!(moved("off", "b", "empty"), None);
    }

    #[test]
    fn a_level_of_the_prompt_is_not_offered_and_counts_as_the_default() {
        let config = json!({"providers": [{"instanceId": "one", "driver": "claudeAgent",
            "models": [{"slug": "m", "name": "M", "capabilities": {"optionDescriptors": [
                {"id": "effort", "label": "Effort", "type": "select", "currentValue": "low",
                 "promptInjectedValues": ["ultrathink"], "options": [
                    {"id": "low", "label": "Low"},
                    {"id": "high", "label": "High", "isDefault": true},
                    {"id": "ultrathink", "label": "Ultrathink"}]},
                {"id": "fastMode", "label": "Fast Mode", "type": "boolean"}]}}]}]});
        let catalog = Catalog::read(&config);
        let model = catalog.model(&on("one", "m", &json!([]))).expect("a model");
        let offered: Vec<&str> = { model.traits[0].offered() }
            .map(|one| one.label.as_str())
            .collect();
        assert_eq!(offered, ["Low", "High"]);
        let level = |options: Value| {
            let selection = on("one", "m", &options);
            chosen(&selection, &model.traits[0]).map(|one| one.label.clone())
        };
        assert_eq!(level(json!([])).as_deref(), Some("Low"));
        let typed = json!([{"id": "effort", "value": "ultrathink"}]);
        assert_eq!(level(typed.clone()).as_deref(), Some("High"));
        // It is sent so too, and a pick keeps every option as it stands.
        let sent = crate::many::dispatched(&config, &on("one", "m", &typed));
        let whole = json!([{"id": "effort", "value": "high"}, {"id": "fastMode", "value": false}]);
        assert_eq!(sent, Some(on("one", "m", &whole).options));
        let picked = crate::many::complete(&config, &on("one", "m", &json!([])));
        let whole = json!([{"id": "effort", "value": "low"}, {"id": "fastMode", "value": false}]);
        assert_eq!(picked, Some(on("one", "m", &whole).options));
        assert!(crate::many::dispatched(&config, &on("one", "gone", &typed)).is_none());
        assert!(same(&on("one", "m", &json!([])), &{
            on("one", "m", &json!([{"id": "fastMode", "value": false}]))
        }));
        assert!(!same(&on("one", "m", &json!([])), &on("one", "m", &whole)));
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
