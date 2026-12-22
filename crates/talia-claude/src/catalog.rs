//! Claude's models and what a model selection means to the CLI: upstream's
//! `claudeModelOptions.ts`, `provider/ClaudeModelCatalog.ts` and the option
//! helpers of `packages/shared/src/model.ts`.
//!
//! The models come from upstream's manifest ([`crate::manifest`]): the one
//! this build ships, or a newer one that was downloaded. A cloud backend's CLI
//! names other ids for them, which [`Catalog::with_routes`] takes.

use std::collections::HashMap;
use std::sync::{LazyLock, OnceLock};

use indexmap::IndexMap;
use regex::Regex;
use serde::Deserialize;
use serde_json::{Map, Value, json};
use talia_claude_events::Models;
use talia_contracts::ProviderOptionSelectionValue;
use talia_model::ModelSelection;
use talia_prims::{DateTimeUtc, js};

use crate::manifest::{self, with_ultracode_toggle};

#[derive(Clone, Debug, Default)]
pub struct Catalog {
    models: Vec<Model>,
}

#[derive(Clone, Debug)]
struct Model {
    slug: String,
    name: String,
    aliases: Vec<String>,
    option_descriptors: Vec<Descriptor>,
    runtime: Runtime,
    /// What the CLI is sent instead of the slug, from its own model list.
    api_model: Option<String>,
}

/// What a manifest's profile says about running a model.
#[derive(Clone, Debug, Default)]
pub struct Runtime {
    /// The effort sent for a chosen one; `null` sends none.
    pub effort_map: IndexMap<String, Option<String>>,
    /// By option id, what each value appends to the model id.
    pub model_suffixes: IndexMap<String, IndexMap<String, String>>,
    pub fixed_context_window_tokens: Option<u64>,
    pub context_window_tokens: IndexMap<String, u64>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
enum Descriptor {
    #[serde(rename_all = "camelCase")]
    Select {
        id: String,
        options: Vec<Choice>,
        #[serde(default)]
        current_value: Option<String>,
        #[serde(default)]
        prompt_injected_values: Vec<String>,
    },
    #[serde(rename_all = "camelCase")]
    Boolean {
        id: String,
        #[serde(default)]
        current_value: Option<bool>,
    },
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Choice {
    id: String,
    #[serde(default)]
    is_default: Option<bool>,
}

#[derive(Clone, Debug, PartialEq)]
enum OptionValue {
    Text(String),
    Flag(bool),
}

/// `CompiledClaudeModelSelection`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Selection {
    pub api_model_id: String,
    pub effort: Option<String>,
    /// An effort Claude only takes as words in the prompt (`ultrathink`).
    pub prompt_effort: Option<String>,
    /// `alwaysThinkingEnabled`, `fastMode` and `ultracode`, those that apply.
    pub settings: Map<String, Value>,
    /// The alias of a custom model named like one of Claude Code's own.
    pub pinned_alias: Option<String>,
    /// Two selections with the same identity run on the same process as it is.
    pub query_identity: String,
}

impl Selection {
    fn flag(&self, key: &str) -> Option<bool> {
        self.settings.get(key).and_then(Value::as_bool)
    }

    /// `canApplyClaudeSelectionLive`: whether a running process can take over
    /// `next`. Thinking and going back to no effort need a new one.
    pub fn can_become(&self, next: &Self) -> bool {
        self.flag("alwaysThinkingEnabled") == next.flag("alwaysThinkingEnabled")
            && (next.effort.is_some() || self.effort.is_none())
            && self.pinned_alias == next.pinned_alias
    }

    /// `claudeLiveSelectionFlagSettings`.
    pub fn live_settings(&self) -> Value {
        let mut settings = Map::new();
        if let Some(effort) = &self.effort {
            settings.insert("effortLevel".into(), effort.as_str().into());
        }
        settings.insert("fastMode".into(), json!(self.flag("fastMode")));
        settings.insert("ultracode".into(), json!(self.flag("ultracode")));
        Value::Object(settings)
    }
}

const EFFORT_LEVELS: [&str; 5] = ["low", "medium", "high", "xhigh", "max"];
const CLAUDE_CODE_ALIASES: [&str; 4] = ["opus", "sonnet", "haiku", "fable"];

impl Catalog {
    /// The models upstream ships.
    pub fn bundled() -> &'static Self {
        static BUNDLED: OnceLock<Catalog> = OnceLock::new();
        BUNDLED.get_or_init(|| Self::of(listed()))
    }

    /// The catalog of a manifest's models.
    #[must_use]
    pub fn of(listed: &[Listed]) -> Self {
        let models = listed.iter().map(|model| {
            let descriptors = model.capabilities.as_ref();
            let descriptors = descriptors.map(|value| &value["optionDescriptors"]);
            Model {
                slug: model.slug.clone(),
                name: model.name.clone(),
                aliases: model.aliases().to_vec(),
                option_descriptors: descriptors
                    .and_then(|descriptors| Vec::deserialize(descriptors).ok())
                    .unwrap_or_default(),
                runtime: model.runtime.clone(),
                api_model: None,
            }
        });
        Self {
            models: models.collect(),
        }
    }

    /// `withClaudeCodeModelRoutes`: on Bedrock, Vertex and the like Claude Code
    /// takes the ids its own model list names, not the first-party slugs.
    /// `reported` is that list as `initialize` answers it. `None` when it
    /// changes nothing.
    #[must_use]
    pub fn with_routes(&self, reported: &[Value]) -> Option<Self> {
        let mut routes: HashMap<&str, &str> = HashMap::new();
        for info in reported {
            let value = info["value"].as_str().unwrap_or("");
            if value == "default" {
                continue;
            }
            let wire = without_window(info["resolvedModel"].as_str().unwrap_or(value));
            let first_party = undecorated(wire);
            if first_party == wire {
                continue;
            }
            if let Some(model) = self.find(&first_party) {
                routes
                    .entry(model.slug.as_str())
                    .or_insert_with(|| without_window(value));
            }
        }
        if routes.is_empty() {
            return None;
        }
        let mut routed = self.clone();
        for model in &mut routed.models {
            model.api_model = routes.get(model.slug.as_str()).map(|id| (*id).to_owned());
        }
        Some(routed)
    }

    /// `scopeClaudeModelCatalog`: the user's custom models take aliases of the
    /// same name, and those with options of their own join the catalog.
    pub fn with_custom_models(&self, custom: &[Value]) -> Self {
        let entries = custom_entries(custom);
        let mut models = self.models.clone();
        for model in &mut models {
            model.aliases.retain(|alias| {
                let alias = js::to_lower_case(alias);
                !entries
                    .iter()
                    .any(|entry| js::to_lower_case(&entry.slug) == alias)
            });
        }
        for entry in entries {
            let Some(descriptors) = entry.descriptors else {
                continue;
            };
            if self.models.iter().any(|model| model.slug == entry.slug) {
                continue;
            }
            let descriptors = Value::Array(with_ultracode_toggle(descriptors));
            models.push(Model {
                slug: entry.slug,
                name: entry.name,
                aliases: Vec::new(),
                option_descriptors: Vec::deserialize(descriptors).unwrap_or_default(),
                runtime: Runtime::default(),
                api_model: None,
            });
        }
        Self { models }
    }

    fn find(&self, slug_or_alias: &str) -> Option<&Model> {
        let value = js::trim(slug_or_alias);
        if value.is_empty() {
            return None;
        }
        let lowered = js::to_lower_case(value);
        self.models
            .iter()
            .find(|model| model.slug == value)
            .or_else(|| {
                self.models.iter().find(|model| {
                    model
                        .aliases
                        .iter()
                        .any(|alias| js::to_lower_case(alias) == lowered)
                })
            })
    }

    /// `compileClaudeModelSelection`.
    pub fn compile(&self, selection: &ModelSelection) -> Selection {
        let slug = selection.model.as_str();
        let model = self.find(slug);
        let chosen = chosen_options(selection);
        let descriptors = descriptors(model, &chosen);
        let supports_flag = |id: &str| {
            descriptors
                .iter()
                .any(|d| matches!(d, Descriptor::Boolean { id: own, .. } if own == id))
        };
        let raw_effort = text_option(&chosen, "effort");

        let resolved = match model {
            None => raw_effort
                .map(js::trim)
                .filter(|effort| EFFORT_LEVELS.contains(effort))
                .map(str::to_owned),
            Some(_) => {
                let only_effort: Vec<_> = raw_effort
                    .filter(|effort| !effort.is_empty())
                    .map(|effort| ("effort".to_owned(), OptionValue::Text(effort.to_owned())))
                    .into_iter()
                    .collect();
                current_text(&self::descriptors(model, &only_effort), "effort")
            }
        };
        let effort = resolved
            .filter(|effort| !effort.is_empty())
            .and_then(|effort| {
                match model.and_then(|model| model.runtime.effort_map.get(&effort)) {
                    Some(mapped) => mapped.clone(),
                    None => Some(effort),
                }
            });

        let mut settings = Map::new();
        if (model.is_none() || supports_flag("thinking"))
            && let Some(thinking) = flag_option(&chosen, "thinking")
        {
            settings.insert("alwaysThinkingEnabled".into(), thinking.into());
        }
        if supports_flag("fastMode") {
            let fast = flag_option(&chosen, "fastMode").unwrap_or(false);
            settings.insert("fastMode".into(), fast.into());
        }
        let ultracode = descriptors.iter().find_map(|d| match d {
            Descriptor::Boolean { id, current_value } if id == "ultracode" => *current_value,
            _ => None,
        });
        if let Some(ultracode) = ultracode {
            settings.insert("ultracode".into(), ultracode.into());
        }

        let api_model_id = api_model_id(model, slug, &descriptors);
        let prompt_effort = raw_effort
            .map(js::trim)
            .filter(|effort| !effort.is_empty())
            .filter(|effort| {
                model.is_some_and(|model| {
                    model.option_descriptors.iter().any(|d| {
                        matches!(d, Descriptor::Select { prompt_injected_values, .. }
                            if prompt_injected_values.iter().any(|value| value == effort))
                    })
                })
            })
            .map(str::to_owned);
        let pinned_alias = (CLAUDE_CODE_ALIASES.contains(&api_model_id.as_str())
            && model.map_or(slug, |model| &model.slug) == api_model_id)
            .then(|| api_model_id.clone());
        let query_identity = talia_json::stringify(&json!({
            "apiModelId": api_model_id,
            "effort": effort,
            "settings": settings,
            "pinnedAlias": pinned_alias,
        }));
        Selection {
            api_model_id,
            effort,
            prompt_effort,
            settings,
            pinned_alias,
            query_identity,
        }
    }
}

fn api_model_id(model: Option<&Model>, slug: &str, descriptors: &[Descriptor]) -> String {
    let Some(model) = model else {
        return slug.to_owned();
    };
    let id = model.api_model.as_ref().unwrap_or(&model.slug);
    for (option, suffixes) in &model.runtime.model_suffixes {
        let suffix = current_text(descriptors, option).and_then(|value| suffixes.get(&value));
        if let Some(suffix) = suffix.filter(|suffix| !suffix.is_empty()) {
            return format!("{id}{suffix}");
        }
    }
    id.clone()
}

fn chosen_options(selection: &ModelSelection) -> Vec<(String, OptionValue)> {
    // The older `{id: value}` form has already become this list when it was read.
    selection
        .options
        .iter()
        .flat_map(|options| options.iter())
        .map(|option| {
            let value = match &option.value {
                ProviderOptionSelectionValue::TrimmedNonEmptyString(text) => {
                    OptionValue::Text(text.as_str().to_owned())
                }
                ProviderOptionSelectionValue::Bool(flag) => OptionValue::Flag(*flag),
            };
            (option.id.as_str().to_owned(), value)
        })
        .collect()
}

/// The first value of an id counts, as `Array.prototype.find` gives it.
fn option<'a>(options: &'a [(String, OptionValue)], id: &str) -> Option<&'a OptionValue> {
    options
        .iter()
        .find(|(own, _)| own == id)
        .map(|(_, value)| value)
}

fn text_option<'a>(options: &'a [(String, OptionValue)], id: &str) -> Option<&'a str> {
    match option(options, id) {
        Some(OptionValue::Text(text)) => Some(text),
        _ => None,
    }
}

fn flag_option(options: &[(String, OptionValue)], id: &str) -> Option<bool> {
    match option(options, id) {
        Some(OptionValue::Flag(flag)) => Some(*flag),
        _ => None,
    }
}

/// `getProviderOptionDescriptors`: the model's options with the chosen values
/// as their current ones.
fn descriptors(model: Option<&Model>, chosen: &[(String, OptionValue)]) -> Vec<Descriptor> {
    let Some(model) = model else {
        return Vec::new();
    };
    let base = &model.option_descriptors;
    let chosen = with_legacy_ultracode(base, chosen);
    base.iter()
        .map(|descriptor| match descriptor {
            Descriptor::Boolean { id, current_value } => Descriptor::Boolean {
                id: id.clone(),
                current_value: flag_option(&chosen, id).or(*current_value),
            },
            Descriptor::Select {
                id,
                options,
                current_value,
                prompt_injected_values,
            } => {
                let raw = match option(&chosen, id) {
                    Some(OptionValue::Text(text)) => Some(text.as_str()),
                    _ => current_value.as_deref(),
                };
                Descriptor::Select {
                    id: id.clone(),
                    options: options.clone(),
                    current_value: choice(
                        options,
                        current_value.as_deref(),
                        prompt_injected_values,
                        raw,
                    )
                    .filter(|value| !value.is_empty()),
                    prompt_injected_values: prompt_injected_values.clone(),
                }
            }
        })
        .collect()
}

/// `resolveDescriptorChoiceValue`.
fn choice(
    options: &[Choice],
    current: Option<&str>,
    injected: &[String],
    raw: Option<&str>,
) -> Option<String> {
    let default = || {
        options
            .iter()
            .find(|option| option.is_default == Some(true))
            .map(|option| option.id.clone())
    };
    let fallback = || current.map(str::to_owned).or_else(default);
    let Some(raw) = raw.map(js::trim).filter(|raw| !raw.is_empty()) else {
        return fallback();
    };
    if options.is_empty() {
        return Some(raw.to_owned());
    }
    let offered = options.iter().any(|option| option.id == raw);
    if offered && injected.iter().any(|value| value == raw) {
        return default();
    }
    if offered {
        Some(raw.to_owned())
    } else {
        fallback()
    }
}

fn current_text(descriptors: &[Descriptor], id: &str) -> Option<String> {
    descriptors.iter().find_map(|descriptor| match descriptor {
        Descriptor::Select {
            id: own,
            options,
            current_value,
            ..
        } if own == id => current_value
            .clone()
            .filter(|value| !value.is_empty())
            .or_else(|| {
                options
                    .iter()
                    .find(|option| option.is_default == Some(true))
                    .map(|option| option.id.clone())
            }),
        _ => None,
    })
}

/// Ultracode was an effort before it became its own switch.
fn with_legacy_ultracode(
    base: &[Descriptor],
    chosen: &[(String, OptionValue)],
) -> Vec<(String, OptionValue)> {
    let has_toggle = base
        .iter()
        .any(|d| matches!(d, Descriptor::Boolean { id, .. } if id == "ultracode"));
    if text_option(chosen, "effort") != Some("ultracode") || !has_toggle {
        return chosen.to_vec();
    }
    let ultracode = OptionValue::Text("ultracode".into());
    let mut out: Vec<_> = chosen
        .iter()
        .map(|(id, value)| {
            if id == "effort" && *value == ultracode {
                (id.clone(), OptionValue::Text("xhigh".into()))
            } else {
                (id.clone(), value.clone())
            }
        })
        .collect();
    if option(chosen, "ultracode").is_none() {
        out.push(("ultracode".into(), OptionValue::Flag(true)));
    }
    out
}

struct CustomModel {
    slug: String,
    name: String,
    descriptors: Option<Vec<Value>>,
}

/// `readCustomModelEntries`.
fn custom_entries(custom: &[Value]) -> Vec<CustomModel> {
    let mut entries: Vec<CustomModel> = Vec::new();
    let text = |value: Option<&Value>| {
        value
            .and_then(Value::as_str)
            .map(|text| js::trim(text).to_owned())
            .filter(|text| !text.is_empty())
    };
    for raw in custom {
        let slug = text(Some(raw)).or_else(|| text(raw.get("slug")));
        let Some(slug) = slug else { continue };
        if entries.iter().any(|entry| entry.slug == slug) {
            continue;
        }
        let descriptors = raw
            .get("capabilities")
            .filter(|capabilities| capabilities.is_object())
            .and_then(|capabilities| match capabilities.get("optionDescriptors") {
                None => Some(Vec::new()),
                Some(descriptors) => Vec::<Descriptor>::deserialize(descriptors)
                    .ok()
                    .and_then(|_| descriptors.as_array().cloned()),
            });
        entries.push(CustomModel {
            name: text(raw.get("name")).unwrap_or_else(|| slug.clone()),
            slug,
            descriptors,
        });
    }
    entries
}

const NEW_FOR_MILLIS: i64 = 7 * 24 * 60 * 60 * 1000;

/// What a model list says about one model of a manifest, and which versions of
/// Claude Code can run it.
#[derive(Clone, Debug)]
pub struct Listed {
    pub slug: String,
    pub name: String,
    pub short_name: Option<String>,
    pub sub_provider: Option<String>,
    pub aliases: Option<Vec<String>>,
    pub is_default: bool,
    pub is_legacy: bool,
    /// An ISO timestamp; the model is shown as new for a week after it.
    pub released_at: Option<String>,
    pub min_version: Option<String>,
    pub max_version_exclusive: Option<String>,
    /// As upstream writes them; `None` for a model without a profile.
    pub capabilities: Option<Value>,
    pub runtime: Runtime,
}

impl Listed {
    /// The effort sent for a chosen one, `None` when choosing it sends none.
    pub fn run_effort<'a>(&'a self, chosen: &'a str) -> Option<&'a str> {
        match self.runtime.effort_map.get(chosen) {
            Some(mapped) => mapped.as_deref(),
            None => Some(chosen),
        }
    }

    #[must_use]
    pub fn aliases(&self) -> &[String] {
        self.aliases.as_deref().unwrap_or_default()
    }

    /// Whether it came out in the week before `now`.
    #[must_use]
    pub fn is_new(&self, now: i64) -> bool {
        !self.is_legacy
            && self
                .released_at
                .as_deref()
                .and_then(DateTimeUtc::parse)
                .is_some_and(|at| (0..NEW_FOR_MILLIS).contains(&(now - at.millis())))
    }

    /// The model as the web app is told of it at `now`.
    #[must_use]
    pub fn server_model(&self, now: i64) -> Value {
        let mut out = json!({"slug": self.slug, "name": self.name});
        if let Some(short) = &self.short_name {
            out["shortName"] = short.as_str().into();
        }
        if let Some(provider) = &self.sub_provider {
            out["subProvider"] = provider.as_str().into();
        }
        if let Some(aliases) = &self.aliases {
            out["aliases"] = json!(aliases);
        }
        if self.is_new(now) {
            out["badge"] = "new".into();
        }
        out["isCustom"] = false.into();
        if self.is_default {
            out["isDefault"] = true.into();
        }
        if self.is_legacy {
            out["isLegacy"] = true.into();
        }
        out["capabilities"] = json!(self.capabilities);
        out
    }
}

/// The bundled models, in upstream's order.
pub fn listed() -> &'static [Listed] {
    manifest::bundled().claude.as_deref().unwrap_or_default()
}

/// Drops a `[1m]`-like suffix.
#[must_use]
pub fn without_window(id: &str) -> &str {
    let suffix = id.strip_suffix(']').and_then(|rest| {
        let open = rest.rfind('[')?;
        // The suffix holds no `]` of its own.
        (!rest[open..].contains(']')).then_some(open)
    });
    js::trim(suffix.map_or(id, |open| &id[..open]))
}

/// Takes off what Bedrock and Vertex add to a model id.
#[must_use]
pub fn undecorated(id: &str) -> String {
    static DECORATIONS: LazyLock<[Option<Regex>; 3]> = LazyLock::new(|| {
        [
            r"^(?:[a-z-]+\.)?anthropic\.",
            r"-v[0-9]+(?::[0-9]+)?$",
            r"@[^@]*$",
        ]
        .map(|pattern| Regex::new(pattern).ok())
    });
    DECORATIONS
        .iter()
        .flatten()
        .fold(id.to_owned(), |id, pattern| {
            pattern.replace(&id, "").into_owned()
        })
}

/// Drops `-YYYYMMDD` at the end.
fn without_date(model: &str) -> &str {
    match model.rsplit_once('-') {
        Some((rest, date)) if date.len() == 8 && date.bytes().all(|b| b.is_ascii_digit()) => rest,
        _ => model,
    }
}

impl Models for Catalog {
    fn slug(&self, model: &str) -> String {
        self.find(model)
            .map_or_else(|| model.to_owned(), |found| found.slug.clone())
    }

    fn reported_slug(&self, model: &str) -> String {
        self.find(model)
            .or_else(|| self.find(without_date(model)))
            .map_or_else(|| model.to_owned(), |found| found.slug.clone())
    }

    fn context_window(&self, selection: &ModelSelection) -> Option<u64> {
        let model = self.find(selection.model.as_str())?;
        if let Some(fixed) = model
            .runtime
            .fixed_context_window_tokens
            .filter(|fixed| *fixed > 0)
        {
            return Some(fixed);
        }
        let descriptors = descriptors(Some(model), &chosen_options(selection));
        let window = current_text(&descriptors, "contextWindow")?;
        model.runtime.context_window_tokens.get(&window).copied()
    }

    fn api_model_id(&self, selection: &ModelSelection) -> String {
        self.compile(selection).api_model_id
    }

    fn offers_effort(&self, model: &str, effort: &str) -> bool {
        self.find(model).is_some_and(|model| {
            model.option_descriptors.iter().any(|descriptor| {
                matches!(descriptor, Descriptor::Select { id, options, .. }
                    if id == "effort" && options.iter().any(|option| option.id == effort))
            })
        })
    }

    fn name(&self, model: &str) -> String {
        self.find(model)
            .map_or_else(|| model.to_owned(), |found| found.name.clone())
    }
}
