//! Claude's models and what a model selection means to the CLI: upstream's
//! `claudeModelOptions.ts`, `provider/ClaudeModelCatalog.ts` and the option
//! helpers of `packages/shared/src/model.ts`.
//!
//! The models are the ones upstream ships, written to `data/model-catalog.json`
//! by `tests/oracle/catalog.mjs`. Upstream can replace them with a downloaded
//! manifest and with the ids a cloud backend reports; both belong to the
//! provider registry and are not here yet.

use std::sync::OnceLock;

use indexmap::IndexMap;
use serde::Deserialize;
use serde_json::{Map, Value, json};
use talia_claude_events::Models;
use talia_contracts::ProviderOptionSelectionValue;
use talia_model::ModelSelection;
use talia_prims::js;

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Catalog {
    models: Vec<Model>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Model {
    slug: String,
    name: String,
    #[serde(default)]
    aliases: Vec<String>,
    #[serde(default)]
    option_descriptors: Vec<Descriptor>,
    #[serde(default)]
    runtime: Runtime,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Runtime {
    /// The effort sent for a chosen one; `null` sends none.
    effort_map: IndexMap<String, Option<String>>,
    /// By option id, what each value appends to the model id.
    model_suffixes: IndexMap<String, IndexMap<String, String>>,
    fixed_context_window_tokens: Option<u64>,
    context_window_tokens: IndexMap<String, u64>,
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
        BUNDLED.get_or_init(|| {
            serde_json::from_str(include_str!("../data/model-catalog.json"))
                .expect("the embedded catalog is generated and tested")
        })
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
            models.push(Model {
                slug: entry.slug,
                name: entry.name,
                aliases: Vec::new(),
                option_descriptors: with_ultracode_toggle(descriptors),
                runtime: Runtime::default(),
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
    for (option, suffixes) in &model.runtime.model_suffixes {
        let suffix = current_text(descriptors, option).and_then(|value| suffixes.get(&value));
        if let Some(suffix) = suffix.filter(|suffix| !suffix.is_empty()) {
            return format!("{}{suffix}", model.slug);
        }
    }
    model.slug.clone()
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

/// `withUltracodeToggle`, for the options of a custom model. The bundled ones
/// have it applied already.
fn with_ultracode_toggle(mut descriptors: Vec<Descriptor>) -> Vec<Descriptor> {
    let found = descriptors.iter().position(|descriptor| {
        matches!(descriptor, Descriptor::Select { id, options, .. }
            if id == "effort" && options.iter().any(|option| option.id == "ultracode"))
    });
    let Some(at) = found else { return descriptors };
    let mut by_default = false;
    if let Some(Descriptor::Select {
        options,
        current_value,
        ..
    }) = descriptors.get_mut(at)
    {
        let default = options
            .iter()
            .find(|option| option.is_default == Some(true))
            .map(|option| option.id.as_str());
        by_default = current_value.as_deref().or(default) == Some("ultracode");
        let has_xhigh = options.iter().any(|option| option.id == "xhigh");
        *options = std::mem::take(options)
            .into_iter()
            .filter_map(|mut option| {
                if option.id == "ultracode" {
                    option.id = "xhigh".into();
                    return (!has_xhigh).then_some(option);
                }
                if by_default {
                    option.is_default = (option.id == "xhigh").then_some(true);
                }
                Some(option)
            })
            .collect();
        if current_value.as_deref() == Some("ultracode") {
            *current_value = Some("xhigh".into());
        }
    }
    descriptors.insert(
        at + 1,
        Descriptor::Boolean {
            id: "ultracode".into(),
            current_value: by_default.then_some(true),
        },
    );
    descriptors
}

struct CustomModel {
    slug: String,
    name: String,
    descriptors: Option<Vec<Descriptor>>,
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
                Some(descriptors) => Vec::deserialize(descriptors).ok(),
            });
        entries.push(CustomModel {
            name: text(raw.get("name")).unwrap_or_else(|| slug.clone()),
            slug,
            descriptors,
        });
    }
    entries
}

/// What a model list says about one of the models upstream ships, and which
/// versions of Claude Code can run it.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Listed {
    pub slug: String,
    pub name: String,
    #[serde(default)]
    pub short_name: Option<String>,
    #[serde(default)]
    pub sub_provider: Option<String>,
    #[serde(default)]
    pub aliases: Vec<String>,
    #[serde(default)]
    pub is_default: bool,
    #[serde(default)]
    pub is_legacy: bool,
    /// An ISO timestamp; the model is shown as new for a week after it.
    #[serde(default)]
    pub released_at: Option<String>,
    #[serde(default)]
    pub min_version: Option<String>,
    #[serde(default)]
    pub max_version_exclusive: Option<String>,
    /// As upstream writes them.
    #[serde(default)]
    pub option_descriptors: Vec<Value>,
    #[serde(default)]
    runtime: Runtime,
}

impl Listed {
    /// The effort sent for a chosen one, `None` when choosing it sends none.
    pub fn run_effort<'a>(&'a self, chosen: &'a str) -> Option<&'a str> {
        match self.runtime.effort_map.get(chosen) {
            Some(mapped) => mapped.as_deref(),
            None => Some(chosen),
        }
    }
}

/// The bundled models, in upstream's order.
pub fn listed() -> &'static [Listed] {
    static LISTED: OnceLock<Vec<Listed>> = OnceLock::new();
    #[derive(Deserialize)]
    struct File {
        models: Vec<Listed>,
    }
    LISTED.get_or_init(|| {
        serde_json::from_str::<File>(include_str!("../data/model-catalog.json"))
            .expect("the embedded catalog is generated and tested")
            .models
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
