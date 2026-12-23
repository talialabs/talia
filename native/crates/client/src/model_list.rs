//! The list of models to choose from (`ModelPickerContent.tsx`, `providerInstances.ts`): the
//! providers with their state, their models in the order to show them, the favourites, which the
//! server keeps in its settings, and the search.

use std::borrow::Cow;
use std::collections::HashSet;

use serde_json::{Value, json};

use crate::{model_names, model_search, settings, usage};

mod mentions;
mod setup;
mod update;
pub use mentions::{Mention, written};
pub use update::Notice;
use update::Updates;

/// Its models are found while it runs, so a chosen one can be missing for a while.
const FOUND_WHILE_RUNNING: [&str; 4] = ["antigravity", "cursor", "pi", "acpRegistry"];
/// Antigravity's marker for "whatever the account has", which is not a model to pick.
pub(crate) const ANTIGRAVITY_DEFAULT: &str = "antigravity-default";

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ModelList {
    /// In the order of the rail: by driver as first seen, each driver's own instance first.
    providers: Vec<Entry>,
    favourites: Vec<(String, String)>,
}

/// One provider instance.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub instance: String,
    pub driver: String,
    pub name: String,
    /// `#rrggbb`, where one is set.
    pub accent: Option<String>,
    /// What tells it from others of its driver.
    pub initials: Option<String>,
    /// Its models can be picked.
    pub ready: bool,
    /// Its name, and what is wrong with it.
    pub tip: String,
    /// What it says where its setup is offered.
    pub setup: Option<String>,
    enabled: bool,
    models: Vec<Listed>,
    /// Where its models run, with why one cannot be used now.
    backends: Vec<(String, Option<String>)>,
    /// Every name a listed or hidden model goes by.
    known: Vec<String>,
    hidden: Vec<String>,
    updates: Updates,
}

impl Entry {
    /// The model it lists under this slug.
    #[must_use]
    pub fn listed(&self, slug: &str) -> Option<&Listed> {
        self.models.iter().find(|one| one.slug == slug)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Listed {
    pub slug: String,
    pub name: String,
    /// The name with where it runs still in it, as the server says it.
    full: String,
    pub short: Option<String>,
    pub backend: Option<String>,
    pub new: bool,
    pub legacy: bool,
    /// It is the chosen one, and its provider no longer lists it.
    pub unavailable: bool,
}

/// A line of the list.
#[derive(Clone, Debug, PartialEq)]
pub enum Line<'a> {
    Model {
        entry: &'a Entry,
        model: Cow<'a, Listed>,
        favourite: bool,
    },
    /// The heading over one backend's models.
    Backend {
        key: String,
        name: &'a str,
        models: usize,
        unavailable: Option<&'a str>,
        open: bool,
    },
    /// Shows or puts away the older models.
    Older { key: String, open: bool },
}

fn text(value: &Value, key: &str) -> String {
    value[key].as_str().unwrap_or_default().to_owned()
}

fn list<'a>(value: &'a Value, key: &str) -> &'a [Value] {
    value[key].as_array().map_or(&[], Vec::as_slice)
}

fn words<'a>(value: &'a Value, key: &str) -> impl Iterator<Item = &'a str> {
    list(value, key).iter().filter_map(Value::as_str)
}

fn older_key(instance: &str) -> String {
    format!("older:{instance}")
}

fn backend_key(instance: &str, name: &str) -> String {
    format!("backend:{instance}:{name}")
}

/// `#rrggbb`, else none (`normalizeProviderAccentColor`).
fn accent(value: &str) -> Option<String> {
    let value = value.trim();
    let digits = value.strip_prefix('#')?;
    let good = digits.len() == 6 && digits.bytes().all(|one| one.is_ascii_hexdigit());
    good.then(|| value.to_owned())
}

/// Two letters for a name (`providerInstanceInitials`): of its two first words, or of its one.
fn initials(name: &str) -> String {
    let apart = |one: char| one.is_whitespace() || "!\"#%&()*,-./:;?@[\\]_{}".contains(one);
    let words = name.split(apart).map(|word| word.trim_matches(['\'', '’']));
    let mut words: Vec<String> = words
        .filter(|word| !word.is_empty())
        .map(str::to_owned)
        .collect();
    if let [only] = words.as_slice() {
        // One word written as `workAccount` is two.
        let mut spaced = String::new();
        let mut before: Option<char> = None;
        for letter in only.chars() {
            if letter.is_uppercase() && before.is_some_and(char::is_lowercase) {
                spaced.push(' ');
            }
            spaced.push(letter);
            before = Some(letter);
        }
        words = spaced.split(' ').map(str::to_owned).collect();
    }
    let take = if words.len() == 1 { 2 } else { 1 };
    let letters = words.iter().take(2);
    letters
        .flat_map(|word| word.chars().take(take))
        .flat_map(char::to_uppercase)
        .collect()
}

/// Whether its models are offered (`isProviderInstancePickerReady`).
fn ready(provider: &Value) -> bool {
    if provider["enabled"] != json!(true) || provider["availability"] == "unavailable" {
        return false;
    }
    let status = provider["status"].as_str().unwrap_or("ready");
    let models = list(provider, "models");
    let backends = provider["subProviders"].as_array();
    if status == "ready" {
        return true;
    }
    if status == "warning"
        && let Some(backends) = backends
    {
        // A warning still offers the backends that report no problem of their own.
        return backends.iter().any(|backend| {
            backend["unavailableReason"].is_null()
                && models
                    .iter()
                    .any(|model| model["subProvider"] == backend["name"])
        });
    }
    if backends.is_some() {
        return false;
    }
    // Also after a check that only failed or ran late.
    provider["modelsRetained"] == json!(true)
        || (status == "warning"
            && provider["installed"] != json!(false)
            && provider["auth"]["status"] == "authenticated"
            && !models.is_empty())
}

fn tip(provider: &Value, name: &str, ready: bool) -> String {
    if ready {
        return name.to_owned();
    }
    let kind = match provider["status"].as_str() {
        Some("error") => "Unavailable",
        Some("warning") => "Limited",
        _ => "Not ready",
    };
    match provider["message"].as_str().map(str::trim) {
        Some(message) if !message.is_empty() => format!("{name}: {kind}. {message}"),
        _ => format!("{name}: {kind}."),
    }
}

fn listed(driver: &str, model: &Value) -> Listed {
    let name = text(model, "name");
    let sub = text(model, "subProvider");
    let short = model_names::short(driver, &name, &text(model, "shortName"));
    Listed {
        slug: text(model, "slug"),
        short,
        name: model_names::unqualified(&name, &sub).to_owned(),
        full: name,
        backend: (!sub.is_empty()).then_some(sub),
        new: model["badge"] == "new",
        legacy: model["isLegacy"] == json!(true),
        unavailable: false,
    }
}

fn entry(config: &Value, provider: &Value) -> Entry {
    let instance = text(provider, "instanceId");
    let driver = text(provider, "driver");
    let name = usage::login_name(&instance, &driver, &text(provider, "displayName"));
    let preferences = &config["settings"]["providerModelPreferences"][&instance];
    let hidden: Vec<String> = words(preferences, "hiddenModels")
        .map(str::to_owned)
        .collect();
    let order: Vec<&str> = words(preferences, "modelOrder").collect();
    let all = list(provider, "models");
    let mut models: Vec<Listed> = all
        .iter()
        .filter(|model| model["isCustom"] == json!(true) || !hidden.contains(&text(model, "slug")))
        .filter(|model| driver != "antigravity" || model["slug"] != ANTIGRAVITY_DEFAULT)
        .map(|model| listed(&driver, model))
        .collect();
    // Those the user put in order first, the rest as they came.
    let place = |model: &Listed| order.iter().position(|one| *one == model.slug);
    models.sort_by_key(|model| place(model).unwrap_or(usize::MAX));
    let known = all.iter().flat_map(|model| {
        let names = [text(model, "slug"), text(model, "name").to_lowercase()];
        names
            .into_iter()
            .chain(words(model, "aliases").map(str::to_owned))
    });
    let ready = ready(provider);
    Entry {
        tip: tip(provider, &name, ready),
        ready,
        setup: setup::offered(provider, ready, !models.is_empty()),
        enabled: provider["enabled"] == json!(true),
        accent: accent(&text(provider, "accentColor")),
        initials: None,
        backends: list(provider, "subProviders")
            .iter()
            .map(|one| {
                let why = one["unavailableReason"].as_str().map(str::to_owned);
                (text(one, "name"), why)
            })
            .collect(),
        known: known.collect(),
        updates: Updates::read(provider),
        hidden,
        models,
        instance,
        driver,
        name,
    }
}

impl ModelList {
    /// Reads the answer of `server.getConfig`.
    #[must_use]
    pub fn read(config: &Value) -> Self {
        let mut entries: Vec<Entry> = list(config, "providers")
            .iter()
            .map(|provider| entry(config, provider))
            .collect();
        let mut drivers: Vec<String> = Vec::new();
        for one in &entries {
            if !drivers.contains(&one.driver) {
                drivers.push(one.driver.clone());
            }
        }
        entries.sort_by_key(|one| {
            let driver = drivers.iter().position(|driver| *driver == one.driver);
            (driver, one.instance != one.driver)
        });
        let marked: Vec<Option<String>> = entries
            .iter()
            .map(|one| {
                let among = entries
                    .iter()
                    .filter(|other| other.enabled && other.driver == one.driver);
                (one.accent.is_some() || among.count() > 1).then(|| initials(&one.name))
            })
            .collect();
        for (one, initials) in entries.iter_mut().zip(marked) {
            one.initials = initials;
        }
        let favourites = list(&config["settings"], "favorites");
        Self {
            providers: entries,
            favourites: favourites
                .iter()
                .map(|one| (text(one, "provider"), text(one, "model")))
                .collect(),
        }
    }

    /// The providers of the rail: those that are on.
    pub fn providers(&self) -> impl Iterator<Item = &Entry> {
        self.providers.iter().filter(|one| one.enabled)
    }

    #[must_use]
    pub fn provider(&self, instance: &str) -> Option<&Entry> {
        self.providers.iter().find(|one| one.instance == instance)
    }

    #[must_use]
    pub fn favourite(&self, instance: &str, model: &str) -> bool {
        self.favourites
            .iter()
            .any(|(one, slug)| one == instance && slug == model)
    }

    /// The models of a provider that can be shown: the chosen one is there even when its
    /// provider has lost it (`appendUnavailableDynamicModelSelection`).
    fn models<'a>(&'a self, entry: &'a Entry, chosen: (&str, &str)) -> Vec<Cow<'a, Listed>> {
        let (instance, slug) = chosen;
        let mine = entry.instance == instance;
        let mut models: Vec<Cow<'a, Listed>> = Vec::new();
        if entry.ready {
            models.extend(entry.models.iter().map(Cow::Borrowed));
        }
        let lost = mine
            && entry.enabled
            && !slug.is_empty()
            && FOUND_WHILE_RUNNING.contains(&entry.driver.as_str())
            && !(entry.driver == "antigravity" && slug == ANTIGRAVITY_DEFAULT)
            && !(entry.driver == "acpRegistry" && slug == "default")
            && !entry.hidden.iter().any(|one| one == slug)
            && !entry
                .known
                .iter()
                .any(|one| one == slug || *one == slug.to_lowercase());
        if lost {
            models.push(Cow::Owned(Listed {
                slug: slug.to_owned(),
                name: slug.to_owned(),
                full: slug.to_owned(),
                short: None,
                backend: None,
                new: false,
                legacy: false,
                unavailable: true,
            }));
        }
        models
    }

    fn line<'a>(&self, entry: &'a Entry, model: Cow<'a, Listed>) -> Line<'a> {
        Line::Model {
            favourite: self.favourite(&entry.instance, &model.slug),
            entry,
            model,
        }
    }

    /// The favourites that can be picked now, in the providers' order.
    fn favoured(&self, chosen: (&str, &str)) -> Vec<Line<'_>> {
        let mut lines = Vec::new();
        for entry in &self.providers {
            for model in self.models(entry, chosen) {
                if self.favourite(&entry.instance, &model.slug) {
                    lines.push(self.line(entry, model));
                }
            }
        }
        lines
    }

    /// The tab the list opens on: the favourites when one can be picked, else the provider of
    /// the chosen model, which is none here.
    #[must_use]
    pub fn first_tab(&self, chosen: (&str, &str)) -> Option<String> {
        let lost = self.provider(chosen.0).is_some_and(|entry| {
            self.models(entry, chosen)
                .iter()
                .any(|model| model.unavailable)
        });
        let setup = self
            .provider(chosen.0)
            .is_some_and(|entry| entry.setup.is_some());
        if lost || setup || self.favoured(chosen).is_empty() {
            Some(chosen.0.to_owned())
        } else {
            None
        }
    }

    /// What is open when the list is: what holds the chosen model.
    #[must_use]
    pub fn opened(&self, chosen: (&str, &str)) -> HashSet<String> {
        let (instance, slug) = chosen;
        let mut open = HashSet::new();
        let model = self
            .provider(instance)
            .and_then(|entry| entry.models.iter().find(|model| model.slug == slug));
        if let Some(model) = model {
            if model.legacy {
                open.insert(older_key(instance));
            }
            if let Some(backend) = &model.backend {
                open.insert(backend_key(instance, backend));
            }
        }
        open
    }

    /// What is said under the list of models that need an update: of the tab's provider, and
    /// while searching of every provider.
    #[must_use]
    pub fn notices(&self, tab: Option<&str>, query: &str) -> Vec<(&str, Notice)> {
        let searching = !query.trim().is_empty();
        self.providers()
            .filter(|one| searching || tab == Some(one.instance.as_str()))
            .filter_map(|one| {
                let notice = one.updates.notice(&one.driver, query)?;
                Some((one.instance.as_str(), notice))
            })
            .collect()
    }

    /// The lines of a tab, or with a query what it finds among all providers. `tab` is a
    /// provider's instance, none for the favourites.
    #[must_use]
    pub fn lines(
        &self,
        tab: Option<&str>,
        query: &str,
        chosen: (&str, &str),
        open: &HashSet<String>,
    ) -> Vec<Line<'_>> {
        if !query.trim().is_empty() {
            return self.found(query, chosen);
        }
        let Some(instance) = tab else {
            return self.favoured(chosen);
        };
        let Some(entry) = self.provider(instance) else {
            return Vec::new();
        };
        let mut models = self.models(entry, chosen);
        models.sort_by_key(|model| !self.favourite(instance, &model.slug));
        if entry.backends.is_empty() {
            return self.with_older(entry, models, open);
        }
        let named = |model: &Listed| {
            entry
                .backends
                .iter()
                .any(|(name, _)| Some(name) == model.backend.as_ref())
        };
        let (grouped, loose): (Vec<_>, Vec<_>) = models.into_iter().partition(|one| named(one));
        let mut lines: Vec<Line<'_>> = loose
            .into_iter()
            .map(|model| self.line(entry, model))
            .collect();
        for (name, unavailable) in &entry.backends {
            let of: Vec<_> = grouped
                .iter()
                .filter(|model| model.backend.as_ref() == Some(name))
                .cloned()
                .collect();
            let key = backend_key(instance, name);
            let open = unavailable.is_none() && open.contains(&key);
            lines.push(Line::Backend {
                key,
                name,
                models: of.len(),
                unavailable: unavailable.as_deref(),
                open,
            });
            if open {
                lines.extend(of.into_iter().map(|model| self.line(entry, model)));
            }
        }
        lines
    }

    /// The older models are put away under one line, unless they are favourites.
    fn with_older<'a>(
        &self,
        entry: &'a Entry,
        models: Vec<Cow<'a, Listed>>,
        open: &HashSet<String>,
    ) -> Vec<Line<'a>> {
        let (older, current): (Vec<_>, Vec<_>) = models
            .into_iter()
            .partition(|model| model.legacy && !self.favourite(&entry.instance, &model.slug));
        let mut lines: Vec<Line<'a>> = current
            .into_iter()
            .map(|model| self.line(entry, model))
            .collect();
        if !older.is_empty() {
            let key = older_key(&entry.instance);
            let open = open.contains(&key);
            lines.push(Line::Older { key, open });
            if open {
                lines.extend(older.into_iter().map(|model| self.line(entry, model)));
            }
        }
        lines
    }

    /// What the query finds, the best first.
    fn found(&self, query: &str, chosen: (&str, &str)) -> Vec<Line<'_>> {
        let mut all = Vec::new();
        for entry in &self.providers {
            for model in self.models(entry, chosen) {
                all.push((entry, model));
            }
        }
        let ranked = model_search::rank(all, query, |(entry, model)| model_search::Searchable {
            driver: &entry.driver,
            provider: &entry.name,
            name: &model.name,
            slug: &model.slug,
            short: model.short.as_deref(),
            backend: model.backend.as_deref(),
            favourite: self.favourite(&entry.instance, &model.slug),
        });
        ranked
            .into_iter()
            .map(|(entry, model)| self.line(entry, model))
            .collect()
    }
}

/// The payload of `server.updateSettings` that marks a model or takes the mark away.
#[must_use]
pub fn favourite(instance: &str, model: &str, on: bool) -> Value {
    let one = json!([{"provider": instance, "model": model, "favorite": on}]);
    settings::patch("setModelFavorites", one)
}

#[cfg(test)]
mod tests;
