//! A provider instance's list of models and the models a person added to it, as the web app's
//! `ProviderModelsSection` shows and changes them. The list is what the server reports for the
//! instance, with the added models taken from the instance's own entry, so that one shows as
//! soon as the settings have it.
//!
//! What is hidden, the order and the favourites are kept apart from the entry
//! (`providerModelPreferences` and `favorites`) and are changed one wish at a time, so two apps
//! do not undo each other.

use std::collections::{BTreeMap, HashMap, HashSet};

use icu_normalizer::ComposingNormalizerBorrowed;
use serde_json::{Map, Value, json};
use talia_prims::js;

use crate::settings::{self, Config};

/// The longest id an added model may have, counted as JavaScript counts.
pub const LONGEST: usize = 256;

/// The list can be filtered once the instance has more models than this.
const FILTERED_ABOVE: usize = 8;

/// Option ids which are a reasoning control whatever their role says.
const EFFORT_IDS: [&str; 8] = [
    "reasoningEffort",
    "effort",
    "reasoning",
    "variant",
    "reasoning_effort",
    "thinking_level",
    "thought_level",
    "thinking",
];

/// What an empty field for a model id shows.
#[must_use]
pub fn placeholder(driver: &str) -> &'static str {
    match driver {
        "codex" => "gpt-6.7-codex-ultra-preview",
        "claudeAgent" => "claude-sonnet-5",
        "cursor" => "claude-sonnet-4-6",
        "opencode" => "openai/gpt-5",
        "pi" => "anthropic/claude-sonnet-5",
        _ => "",
    }
}

/// Whether a person can add models to an instance of this driver.
#[must_use]
pub fn takes_own(driver: &str) -> bool {
    driver != "antigravity"
}

/// A model a person added, as the instance's `config.customModels` keeps it.
#[derive(Clone, Debug, PartialEq)]
pub struct Own {
    pub slug: String,
    pub name: String,
    capabilities: Option<Value>,
}

impl Own {
    #[must_use]
    pub fn new(slug: &str) -> Self {
        Self {
            slug: slug.to_owned(),
            name: slug.to_owned(),
            capabilities: None,
        }
    }

    /// One with a name and options a person gave it. No name is the id itself.
    pub(crate) fn defined(slug: &str, name: &str, capabilities: Option<Value>) -> Self {
        Self {
            slug: slug.to_owned(),
            name: if name.is_empty() { slug } else { name }.to_owned(),
            capabilities,
        }
    }

    pub(crate) fn capabilities(&self) -> &Value {
        self.capabilities.as_ref().unwrap_or(&Value::Null)
    }

    /// The bare id, or what else there is to say about it (`toCustomModelSetting`).
    fn setting(&self) -> Value {
        let name = (self.name != self.slug).then_some(&self.name);
        let options = self.capabilities.as_ref();
        if name.is_none() && options.is_none() {
            return self.slug.clone().into();
        }
        let mut entry = Map::from_iter([("slug".to_owned(), self.slug.clone().into())]);
        if let Some(name) = name {
            entry.insert("name".to_owned(), name.clone().into());
        }
        if let Some(options) = options {
            entry.insert("capabilities".to_owned(), options.clone());
        }
        entry.into()
    }
}

fn trimmed(value: &Value) -> Option<&str> {
    value.as_str().map(js::trim).filter(|text| !text.is_empty())
}

/// The options of an added model, when it names any.
fn options(capabilities: &Value) -> Option<Value> {
    let all = capabilities["optionDescriptors"].as_array()?;
    (!all.is_empty()).then(|| json!({ "optionDescriptors": all }))
}

/// The models an instance's entry says were added (`readCustomModelEntries`).
#[must_use]
pub fn own(entry: &Map<String, Value>) -> Vec<Own> {
    if entry.get("driver").and_then(Value::as_str) == Some("antigravity") {
        return Vec::new();
    }
    let all = entry
        .get("config")
        .and_then(|config| config["customModels"].as_array());
    let mut seen = HashSet::new();
    all.into_iter()
        .flatten()
        .filter_map(|raw| {
            let slug = trimmed(if raw.is_string() { raw } else { &raw["slug"] })?;
            if !seen.insert(slug.to_owned()) {
                return None;
            }
            Some(Own {
                slug: slug.to_owned(),
                name: trimmed(&raw["name"]).unwrap_or(slug).to_owned(),
                capabilities: options(&raw["capabilities"]),
            })
        })
        .collect()
}

/// Puts these into an instance's entry as its added models.
pub fn set_own(entry: &mut Map<String, Value>, models: &[Own]) {
    let mut config = match entry.get("config") {
        Some(Value::Object(config)) => config.clone(),
        _ => Map::new(),
    };
    let models: Vec<Value> = models.iter().map(Own::setting).collect();
    config.insert("customModels".to_owned(), models.into());
    entry.insert("config".to_owned(), config.into());
}

/// A model of an instance.
#[derive(Clone, Debug, PartialEq)]
pub struct Model {
    pub slug: String,
    pub name: String,
    /// Added by a person. Such a one cannot be hidden.
    pub custom: bool,
    capabilities: Value,
}

impl Model {
    pub(crate) fn read(model: &Value) -> Option<Self> {
        let slug = model["slug"].as_str()?;
        Some(Self {
            slug: slug.to_owned(),
            name: model["name"].as_str().unwrap_or(slug).to_owned(),
            custom: model["isCustom"] == true,
            capabilities: model["capabilities"].clone(),
        })
    }

    pub(crate) fn descriptors(&self) -> impl Iterator<Item = &Value> {
        let all = self.capabilities["optionDescriptors"].as_array();
        all.into_iter().flatten()
    }

    fn reasons(&self) -> bool {
        self.descriptors().any(|one| {
            (one["type"] == "select" && one["role"] == "reasoning")
                || one["id"]
                    .as_str()
                    .is_some_and(|id| EFFORT_IDS.contains(&id))
        })
    }

    fn has_fast_mode(&self) -> bool {
        self.descriptors().any(|one| {
            let fast = |option: &Value| option["id"] == "fast" || option["label"] == "Fast";
            one["id"] == "fastMode"
                || (one["id"] == "serviceTier"
                    && one["type"] == "select"
                    && one["options"]
                        .as_array()
                        .is_some_and(|all| all.iter().any(fast)))
        })
    }

    /// What is said about a model besides its name. Reasoning is the usual thing, so only its
    /// absence is said, and only where `others_reason`: an added model or one which leaves the
    /// choice to the provider tells nothing about it.
    #[must_use]
    pub fn details(&self, others_reason: bool) -> Vec<String> {
        let mut said = Vec::new();
        if self.name != self.slug {
            said.push(self.slug.clone());
        }
        if self.custom {
            said.push("custom".to_owned());
        }
        if self.has_fast_mode() {
            said.push("Fast mode".to_owned());
        }
        if others_reason
            && !self.custom
            && self.capabilities.is_object()
            && self.slug != "default"
            && self.slug != "auto"
            && !self.reasons()
        {
            said.push("No reasoning".to_owned());
        }
        said
    }
}

/// The models of an instance: what the server reports, then what was added
/// (`deriveProviderModelsForDisplay`).
#[must_use]
pub fn models(config: &Config, instance: &str, entry: &Map<String, Value>) -> Vec<Model> {
    let providers = config.value()["providers"].as_array();
    let reported: Vec<Model> = providers
        .into_iter()
        .flatten()
        .find(|one| one["instanceId"] == instance)
        .and_then(|one| one["models"].as_array())
        .into_iter()
        .flatten()
        .filter_map(Model::read)
        .collect();
    let mut models: Vec<Model> = reported.iter().filter(|one| !one.custom).cloned().collect();
    let built_in: HashSet<String> = models.iter().map(|one| one.slug.clone()).collect();
    for added in own(entry) {
        if built_in.contains(&added.slug) {
            continue;
        }
        let known = reported
            .iter()
            .rfind(|one| one.custom && one.slug == added.slug);
        let capabilities = added
            .capabilities
            .or_else(|| known.map(|one| one.capabilities.clone()))
            .unwrap_or_default();
        models.push(Model {
            slug: added.slug,
            name: added.name,
            custom: true,
            capabilities,
        });
    }
    models
}

/// Why a typed id cannot be added, or the id to add.
///
/// # Errors
///
/// What the web app says under the field.
pub fn checked(typed: &str, models: &[Model], added: &[Own]) -> Result<String, String> {
    let slug = js::trim(typed);
    if slug.is_empty() {
        Err("Enter a model slug.".to_owned())
    } else if models.iter().any(|one| !one.custom && one.slug == slug) {
        Err("That model is already built in.".to_owned())
    } else if js::utf16_len(slug) > LONGEST {
        Err(format!("Model slugs must be {LONGEST} characters or less."))
    } else if added.iter().any(|one| one.slug == slug) {
        Err("That custom model is already saved.".to_owned())
    } else {
        Ok(slug.to_owned())
    }
}

/// What a person chose about an instance's list.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Preferences {
    pub hidden: Vec<String>,
    pub order: Vec<String>,
    pub favourites: Vec<String>,
}

fn words(value: &Value) -> Vec<String> {
    let all = value.as_array().into_iter().flatten();
    all.filter_map(Value::as_str).map(str::to_owned).collect()
}

/// One change of the preferences, said as what is wished for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Change {
    /// Each model, and whether it is to be hidden.
    Hidden(Vec<(String, bool)>),
    Order(Vec<String>),
    /// Each model, and whether it is to be a favourite.
    Favourites(Vec<(String, bool)>),
}

impl Change {
    /// What `server.updateSettings` is sent.
    #[must_use]
    pub fn payload(&self, instance: &str) -> Value {
        let each = |all: &[(String, bool)], key: &str| -> Value {
            let one = |(model, wished): &(String, bool)| {
                let mut entry = json!({ "provider": instance, "model": model });
                entry[key] = (*wished).into();
                entry
            };
            all.iter().map(one).collect::<Vec<_>>().into()
        };
        match self {
            Self::Hidden(all) => settings::patch("setModelsHidden", each(all, "hidden")),
            Self::Order(order) => settings::patch(
                "setProviderModelOrder",
                json!({ "provider": instance, "modelOrder": order }),
            ),
            Self::Favourites(all) => settings::patch("setModelFavorites", each(all, "favorite")),
        }
    }
}

impl Preferences {
    /// What the settings say about this instance.
    #[must_use]
    pub fn read(settings: &Value, instance: &str) -> Self {
        let own = &settings["providerModelPreferences"][instance];
        let favourites = settings["favorites"].as_array().into_iter().flatten();
        Self {
            hidden: words(&own["hiddenModels"]),
            order: words(&own["modelOrder"]),
            favourites: favourites
                .filter(|one| one["provider"] == instance)
                .filter_map(|one| one["model"].as_str().map(str::to_owned))
                .collect(),
        }
    }

    /// As the server will have it.
    pub fn apply(&mut self, change: &Change) {
        match change {
            Change::Hidden(all) => {
                for (model, hidden) in all {
                    self.hidden.retain(|one| one != model);
                    if *hidden {
                        self.hidden.push(model.clone());
                    }
                }
            }
            Change::Order(order) => self.order.clone_from(order),
            Change::Favourites(all) => {
                for (model, favourite) in all {
                    if !favourite {
                        self.favourites.retain(|one| one != model);
                    } else if !self.favours(model) {
                        self.favourites.push(model.clone());
                    }
                }
            }
        }
    }

    fn hides(&self, slug: &str) -> bool {
        self.hidden.iter().any(|one| one == slug)
    }

    fn favours(&self, slug: &str) -> bool {
        self.favourites.iter().any(|one| one == slug)
    }

    /// The change a model's switch asks for, if it asks for one.
    #[must_use]
    pub fn show(&self, slug: &str, shown: bool) -> Option<Change> {
        (shown == self.hides(slug)).then(|| Change::Hidden(vec![(slug.to_owned(), !shown)]))
    }

    /// The change a model's star asks for.
    #[must_use]
    pub fn star(&self, slug: &str) -> Change {
        Change::Favourites(vec![(slug.to_owned(), !self.favours(slug))])
    }

    /// What goes with an added model that is removed.
    #[must_use]
    pub fn forget(&self, slug: &str) -> Vec<Change> {
        let order = self.order.iter().filter(|one| *one != slug);
        let mut changes = vec![Change::Order(order.cloned().collect())];
        if self.favours(slug) {
            changes.push(Change::Favourites(vec![(slug.to_owned(), false)]));
        }
        changes
    }
}

/// "Enable all" or "Disable all", and what it changes. Only what the server reports can be
/// hidden, so an instance with none has no such button.
#[must_use]
pub fn all_at_once(models: &[Model], preferences: &Preferences) -> Option<(&'static str, Change)> {
    let built_in: Vec<&Model> = models.iter().filter(|one| !one.custom).collect();
    if built_in.is_empty() {
        return None;
    }
    let all_hidden = built_in.iter().all(|one| preferences.hides(&one.slug));
    let label = if all_hidden {
        "Enable all"
    } else {
        "Disable all"
    };
    let changes = built_in
        .iter()
        .map(|one| (one.slug.clone(), !all_hidden))
        .collect();
    Some((label, Change::Hidden(changes)))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Group {
    Favourite,
    Visible,
    Hidden,
}

/// A line of the list.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub model: Model,
    /// Which part of the list it stands in.
    pub group: Group,
    /// Its switch is off.
    pub hidden: bool,
    pub details: Vec<String>,
    /// It can be moved up, or down, within its part.
    pub up: bool,
    pub down: bool,
}

/// The list in its order: the favourites, the shown, the hidden. A favourite the server no
/// longer reports has a line too, or its star could not be taken off. `held` says for a model
/// switched since the page was opened whether it was hidden before: it stays where it was.
#[must_use]
pub fn rows(
    models: &[Model],
    preferences: &Preferences,
    held: &BTreeMap<String, bool>,
) -> Vec<Row> {
    let others_reason = models.iter().any(Model::reasons);
    let reported: HashSet<&str> = models.iter().map(|one| one.slug.as_str()).collect();
    let mut listed = models.to_vec();
    for slug in &preferences.favourites {
        if !reported.contains(slug.as_str()) {
            listed.push(Model {
                slug: slug.clone(),
                name: slug.clone(),
                custom: false,
                capabilities: Value::Null,
            });
        }
    }
    let placed = |model: &Model| {
        if preferences.favours(&model.slug) {
            return Group::Favourite;
        }
        let was = held.get(&model.slug).copied();
        if !model.custom && was.unwrap_or_else(|| preferences.hides(&model.slug)) {
            Group::Hidden
        } else {
            Group::Visible
        }
    };
    // As `Map` does, the last place of a slug counts.
    let ranked: HashMap<&str, usize> = preferences
        .order
        .iter()
        .enumerate()
        .map(|(at, slug)| (slug.as_str(), at))
        .collect();
    let original: HashMap<&str, usize> = listed
        .iter()
        .enumerate()
        .map(|(at, one)| (one.slug.as_str(), at))
        .collect();
    let mut sorted: Vec<(Group, &Model)> = listed.iter().map(|one| (placed(one), one)).collect();
    sorted.sort_by_key(|(group, one)| {
        let part = match group {
            Group::Favourite => 0,
            Group::Visible => 1,
            Group::Hidden => 2,
        };
        let chosen = ranked.get(one.slug.as_str()).copied();
        let reported = original.get(one.slug.as_str()).copied();
        (part, chosen.unwrap_or(usize::MAX), reported)
    });
    sorted
        .iter()
        .enumerate()
        .map(|(at, &(group, model))| {
            let same = |at: Option<usize>| {
                at.and_then(|at| sorted.get(at))
                    .is_some_and(|other| other.0 == group)
            };
            Row {
                model: model.clone(),
                group,
                hidden: !model.custom && preferences.hides(&model.slug),
                details: model.details(others_reason),
                up: same(at.checked_sub(1)),
                down: same(at.checked_add(1)),
            }
        })
        .collect()
}

/// The new order when a line is moved by one, within its part.
#[must_use]
pub fn moved(rows: &[Row], slug: &str, down: bool) -> Option<Change> {
    let at = rows.iter().position(|row| row.model.slug == slug)?;
    let row = &rows[at];
    if !(if down { row.down } else { row.up }) {
        return None;
    }
    let mut order: Vec<String> = rows.iter().map(|row| row.model.slug.clone()).collect();
    order.swap(at, if down { at + 1 } else { at - 1 });
    Some(Change::Order(order))
}

/// Whether the list has a field to filter it with.
#[must_use]
pub fn can_filter(models: &[Model]) -> bool {
    models.len() > FILTERED_ABOVE
}

fn folded(text: &str) -> String {
    let composed = ComposingNormalizerBorrowed::new_nfc().normalize(text);
    js::to_lower_case(&composed)
}

/// What a typed filter looks for: nothing when the list cannot be filtered or nothing is typed.
#[must_use]
pub fn sought(models: &[Model], typed: &str) -> Option<String> {
    let sought = folded(js::trim(typed));
    (can_filter(models) && !sought.is_empty()).then_some(sought)
}

/// Whether a line is left when `sought` is looked for.
#[must_use]
pub fn finds(row: &Row, sought: &str) -> bool {
    folded(&row.model.name).contains(sought) || folded(&row.model.slug).contains(sought)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use serde_json::{Map, Value, json};

    use super::*;

    fn expected() -> Value {
        let recorded = include_str!("../tests/upstream/expected/provider_models.json");
        serde_json::from_str(recorded).expect("recorded answers")
    }

    fn object(value: &Value) -> Map<String, Value> {
        value.as_object().cloned().unwrap_or_default()
    }

    fn server(case: &Value) -> Config {
        let mut config = Config::default();
        config.apply(&json!({ "type": "snapshot", "config": {
            "providers": [{ "instanceId": "one", "models": case["reported"] }],
            "settings": case["settings"],
        }}));
        config
    }

    fn pairs(value: &Value) -> Vec<(String, bool)> {
        let all = value.as_array().into_iter().flatten();
        all.map(|one| (one[0].as_str().expect("slug").to_owned(), one[1] == true))
            .collect()
    }

    fn row_of(row: &Row) -> Value {
        json!({
            "slug": row.model.slug,
            "name": row.model.name,
            "custom": row.model.custom,
            "group": match row.group {
                Group::Favourite => "favorite",
                Group::Visible => "visible",
                Group::Hidden => "hidden",
            },
            "hidden": row.hidden,
            "details": row.details,
            "up": row.up,
            "down": row.down,
        })
    }

    #[test]
    fn the_list_is_the_web_apps() {
        for case in expected()["lists"].as_array().expect("lists") {
            let name = case["name"].as_str().expect("name");
            let config = server(case);
            let entry = object(&case["settings"]["providerInstances"]["one"]);
            let models = models(&config, "one", &entry);
            let preferences = Preferences::read(config.settings(), "one");
            let held: BTreeMap<String, bool> = pairs(&case["held"]).into_iter().collect();
            let rows = rows(&models, &preferences, &held);
            let got: Vec<Value> = rows.iter().map(row_of).collect();
            assert_eq!(Value::from(got), case["rows"], "{name}: rows");
            assert_eq!(can_filter(&models), case["canFilter"] == true, "{name}");
            for filtered in case["filters"].as_array().expect("filters") {
                let typed = filtered["typed"].as_str().expect("typed");
                let left: Vec<&str> = match sought(&models, typed) {
                    Some(sought) => rows
                        .iter()
                        .filter(|row| finds(row, &sought))
                        .map(|row| row.model.slug.as_str())
                        .collect(),
                    None => rows.iter().map(|row| row.model.slug.as_str()).collect(),
                };
                assert_eq!(json!(left), filtered["left"], "{name}: filter {typed:?}");
            }
            let bulk = all_at_once(&models, &preferences).map(|(label, change)| {
                json!({ "label": label, "patch": change.payload("one")["patch"] })
            });
            assert_eq!(json!(bulk), case["bulk"], "{name}: all at once");
        }
    }

    #[test]
    fn what_a_press_sends_is_what_the_web_app_sends() {
        for case in expected()["presses"].as_array().expect("presses") {
            let name = case["name"].as_str().expect("name");
            let config = server(case);
            let entry = object(&case["settings"]["providerInstances"]["one"]);
            let models = models(&config, "one", &entry);
            let mut preferences = Preferences::read(config.settings(), "one");
            let rows = rows(&models, &preferences, &BTreeMap::new());
            let slug = case["press"]["slug"].as_str().unwrap_or_default();
            let changes: Vec<Change> = match case["press"]["kind"].as_str().expect("kind") {
                "show" => {
                    let shown = case["press"]["shown"] == true;
                    preferences.show(slug, shown).into_iter().collect()
                }
                "star" => vec![preferences.star(slug)],
                "move" => {
                    let down = case["press"]["down"] == true;
                    moved(&rows, slug, down).into_iter().collect()
                }
                "bulk" => all_at_once(&models, &preferences)
                    .map(|(_, change)| change)
                    .into_iter()
                    .collect(),
                "remove" => preferences.forget(slug),
                other => panic!("{other}"),
            };
            let got: Vec<Value> = changes
                .iter()
                .map(|change| change.payload("one")["patch"].clone())
                .collect();
            assert_eq!(Value::from(got), case["patches"], "{name}");
            for change in &changes {
                preferences.apply(change);
            }
            // What the server makes of them is what is expected meanwhile.
            let after = Preferences::read(&case["after"], "one");
            assert_eq!(preferences, after, "{name}: meanwhile");
        }
    }

    #[test]
    fn adding_and_removing_a_model_writes_the_entry_the_web_app_writes() {
        for case in expected()["own"].as_array().expect("own") {
            let name = case["name"].as_str().expect("name");
            let config = server(case);
            let mut entry = object(&case["settings"]["providerInstances"]["one"]);
            let models = models(&config, "one", &entry);
            let mut added = own(&entry);
            let error = if let Some(typed) = case["type"].as_str() {
                match checked(typed, &models, &added) {
                    Ok(slug) => {
                        added.push(Own::new(&slug));
                        None
                    }
                    Err(error) => Some(error),
                }
            } else {
                added.retain(|one| Some(one.slug.as_str()) != case["remove"].as_str());
                None
            };
            assert_eq!(json!(error), case["error"], "{name}");
            if error.is_none() {
                set_own(&mut entry, &added);
                assert_eq!(Value::from(entry), case["entry"], "{name}");
            }
        }
    }

    #[test]
    fn a_driver_without_own_models_reads_none() {
        let entry = object(&json!({
            "driver": "antigravity",
            "config": { "customModels": ["left-over"] },
        }));
        assert!(own(&entry).is_empty());
        assert!(!takes_own("antigravity"));
        assert_eq!(placeholder("grok"), "");
    }
}
