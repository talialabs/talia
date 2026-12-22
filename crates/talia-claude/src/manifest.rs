//! Upstream's model manifest (`provider/ModelManifest.ts`,
//! `providerCompatibility.ts`, `ClaudeModelManifest.ts`): the shape it takes,
//! and the Claude models it lists. One that does not read in every part is
//! refused whole, so that a strange answer changes nothing.

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use indexmap::IndexMap;
use regex::Regex;
use serde::{Deserialize, Deserializer};
use serde_json::{Value, json};
use talia_claude_cli::executable::compare_versions;
use talia_contracts::{
    ModelCapabilities, ServerProviderCompatibilityStatus, TrimmedNonEmptyString,
};
use talia_prims::DateTimeUtc;

use crate::catalog::{Listed, Runtime};

/// The manifest this build ships, a copy of upstream's.
pub(crate) const BUNDLED: &str = include_str!("../data/model-manifest.json");

/// A manifest that reads.
#[derive(Debug)]
pub struct Manifest {
    /// What it says it was written at, 0 when that does not read.
    pub updated_at_ms: i64,
    pub updated_at: Option<String>,
    /// Claude's models. `None` when it says nothing about them, and the
    /// bundled ones stand.
    pub claude: Option<Vec<Listed>>,
    /// How it rates the providers' versions.
    pub(crate) policies: Vec<Policy>,
}

/// Upstream's `Schema.optional` takes a missing key, but no `null`.
fn present<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
    deserializer: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(deserializer).map(Some)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Envelope {
    version: f64,
    #[serde(default, deserialize_with = "present")]
    updated_at: Option<String>,
    #[serde(default, deserialize_with = "present")]
    compatibility: Option<Vec<Policy>>,
    /// Read only to refuse one that is no list of names.
    #[allow(dead_code)]
    current_models: HashMap<String, Vec<String>>,
    #[serde(default, deserialize_with = "present")]
    providers: Option<HashMap<String, Provider>>,
}

#[derive(Deserialize)]
struct Provider {
    #[serde(default, deserialize_with = "present")]
    defaults: Option<Defaults>,
    profiles: HashMap<String, Profile>,
    models: Vec<Model>,
}

#[derive(Deserialize)]
struct Defaults {
    #[serde(default, deserialize_with = "present")]
    chat: Option<TrimmedNonEmptyString>,
}

#[derive(Deserialize)]
struct Profile {
    #[serde(default, deserialize_with = "present")]
    capabilities: Option<ModelCapabilities>,
    #[serde(default, deserialize_with = "present")]
    adapter: Option<Value>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Model {
    slug: TrimmedNonEmptyString,
    name: TrimmedNonEmptyString,
    #[serde(default, deserialize_with = "present")]
    short_name: Option<TrimmedNonEmptyString>,
    #[serde(default, deserialize_with = "present")]
    sub_provider: Option<TrimmedNonEmptyString>,
    #[serde(default, deserialize_with = "present")]
    aliases: Option<Vec<TrimmedNonEmptyString>>,
    status: Status,
    #[serde(default, deserialize_with = "present")]
    released_at: Option<String>,
    #[serde(default, deserialize_with = "present")]
    profile: Option<TrimmedNonEmptyString>,
    #[serde(default, deserialize_with = "present")]
    adapter: Option<Value>,
}

#[derive(Clone, Copy, PartialEq, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Status {
    Current,
    Legacy,
}

/// `ProviderCompatibilityPolicy`, as far as its shape goes.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Policy {
    pub(crate) driver: TrimmedNonEmptyString,
    pub(crate) t3_code_range: TrimmedNonEmptyString,
    #[serde(default, deserialize_with = "present")]
    pub(crate) version_pattern: Option<TrimmedNonEmptyString>,
    #[serde(default, deserialize_with = "present")]
    pub(crate) recommended_range: Option<TrimmedNonEmptyString>,
    #[serde(default, deserialize_with = "present")]
    pub(crate) recommended_version: Option<TrimmedNonEmptyString>,
    pub(crate) ranges: Vec<PolicyRange>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct PolicyRange {
    pub(crate) range: TrimmedNonEmptyString,
    pub(crate) status: ServerProviderCompatibilityStatus,
}

impl Policy {
    fn reads(&self) -> bool {
        static BOUND: LazyLock<Option<Regex>> =
            LazyLock::new(|| Regex::new(r"^(?:\^|>=|>|<=|<|=)?v?[0-9]+(?:\.[0-9]+){0,2}$").ok());
        static STABLE: LazyLock<Option<Regex>> =
            LazyLock::new(|| Regex::new(r"^[0-9]+\.[0-9]+\.[0-9]+$").ok());
        let range = |range: &TrimmedNonEmptyString| {
            BOUND.as_ref().is_some_and(|bound| {
                range.as_str().split("||").all(|group| {
                    let mut bounds = group.split_whitespace().peekable();
                    bounds.peek().is_some() && bounds.all(|one| bound.is_match(one))
                })
            })
        };
        range(&self.t3_code_range)
            && self.recommended_range.as_ref().is_none_or(range)
            && self.ranges.iter().all(|entry| range(&entry.range))
            && self.recommended_version.as_ref().is_none_or(|version| {
                STABLE
                    .as_ref()
                    .is_some_and(|stable| stable.is_match(version.as_str()))
            })
    }
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct ProfileAdapter {
    #[serde(deserialize_with = "present")]
    claude_code: Option<ProfileRuntime>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct ProfileRuntime {
    #[serde(deserialize_with = "present")]
    effort_map: Option<IndexMap<String, Option<TrimmedNonEmptyString>>>,
    #[serde(deserialize_with = "present")]
    model_suffixes: Option<IndexMap<String, IndexMap<String, TrimmedNonEmptyString>>>,
    #[serde(deserialize_with = "present")]
    context_window_tokens: Option<IndexMap<String, f64>>,
    #[serde(deserialize_with = "present")]
    fixed_context_window_tokens: Option<f64>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct ModelAdapter {
    #[serde(deserialize_with = "present")]
    claude_code: Option<Versions>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Versions {
    #[serde(deserialize_with = "present")]
    min_version: Option<TrimmedNonEmptyString>,
    #[serde(deserialize_with = "present")]
    max_version_exclusive: Option<TrimmedNonEmptyString>,
}

/// `parseSemver(version) !== null`.
fn is_version(version: &str) -> bool {
    let version = version.trim();
    let version = version.split('+').next().unwrap_or_default();
    let main = version.split('-').next().unwrap_or_default();
    let mut segments: Vec<&str> = main.split('.').map(str::trim).collect();
    if segments.iter().any(|segment| segment.is_empty()) {
        return false;
    }
    while segments.len() < 3 {
        segments.push("0");
    }
    if let Some(first) = segments.first_mut() {
        *first = first.strip_prefix('v').unwrap_or(first);
    }
    segments.len() == 3
        && segments
            .iter()
            .all(|segment| !segment.is_empty() && segment.bytes().all(|b| b.is_ascii_digit()))
}

/// `adapter ?? {}`, which has to be an object.
fn adapter<T: Default + for<'de> Deserialize<'de>>(value: Option<&Value>) -> Option<T> {
    match value {
        None | Some(Value::Null) => Some(T::default()),
        Some(value) if value.is_object() => T::deserialize(value).ok(),
        Some(_) => None,
    }
}

impl ModelAdapter {
    fn read(value: Option<&Value>) -> Option<Versions> {
        let versions = adapter::<Self>(value)?.claude_code.unwrap_or_default();
        let min = versions.min_version.as_ref().map(|v| v.as_str());
        let max = versions.max_version_exclusive.as_ref().map(|v| v.as_str());
        let each = min.into_iter().chain(max).all(is_version);
        let ordered = min
            .zip(max)
            .is_none_or(|(min, max)| compare_versions(min, max) == Ordering::Less);
        (each && ordered).then_some(versions)
    }
}

/// Keys are read as their values are: trimmed, and not blank.
fn keys<T>(map: IndexMap<String, T>) -> Option<IndexMap<String, T>> {
    map.into_iter()
        .map(|(key, value)| {
            let key = TrimmedNonEmptyString::new(key.as_str()).ok()?;
            Some((key.as_str().to_owned(), value))
        })
        .collect()
}

fn runtime(value: Option<&Value>) -> Option<Runtime> {
    let read = adapter::<ProfileAdapter>(value)?
        .claude_code
        .unwrap_or_default();
    let text = |value: TrimmedNonEmptyString| value.as_str().to_owned();
    let effort_map = keys(read.effort_map.unwrap_or_default())?
        .into_iter()
        .map(|(effort, sent)| (effort, sent.map(text)))
        .collect();
    let model_suffixes = keys(read.model_suffixes.unwrap_or_default())?
        .into_iter()
        .map(|(option, suffixes)| {
            let suffixes = keys(suffixes)?;
            let suffixes = suffixes
                .into_iter()
                .map(|(value, suffix)| (value, text(suffix)));
            Some((option, suffixes.collect()))
        })
        .collect::<Option<_>>()?;
    // A window is a whole number of tokens; anything else counts as none.
    let tokens = |count: f64| count.max(0.0) as u64;
    let context_window_tokens = keys(read.context_window_tokens.unwrap_or_default())?
        .into_iter()
        .map(|(window, count)| (window, tokens(count)))
        .collect();
    Some(Runtime {
        effort_map,
        model_suffixes,
        fixed_context_window_tokens: read.fixed_context_window_tokens.map(tokens),
        context_window_tokens,
    })
}

/// `withUltracodeToggle`: ultracode was an effort before it became a switch of
/// its own.
#[must_use]
pub fn with_ultracode_toggle(mut descriptors: Vec<Value>) -> Vec<Value> {
    let found = descriptors.iter().position(|descriptor| {
        descriptor["id"] == "effort"
            && descriptor["type"] == "select"
            && descriptor["options"]
                .as_array()
                .is_some_and(|options| options.iter().any(|option| option["id"] == "ultracode"))
    });
    let Some(at) = found else { return descriptors };
    let effort = &mut descriptors[at];
    let options = effort["options"].as_array().cloned().unwrap_or_default();
    let default = effort["currentValue"].as_str().or_else(|| {
        options
            .iter()
            .find(|option| option["isDefault"] == true)
            .and_then(|option| option["id"].as_str())
    });
    let by_default = default == Some("ultracode");
    let has_xhigh = options.iter().any(|option| option["id"] == "xhigh");
    let options: Vec<Value> = options
        .into_iter()
        .filter_map(|mut option| {
            let is_default = option["isDefault"] == true;
            if option["id"] == "ultracode" {
                if has_xhigh {
                    return None;
                }
                let mut replaced = json!({"id": "xhigh", "label": "Extra High"});
                if is_default {
                    replaced["isDefault"] = true.into();
                }
                return Some(replaced);
            }
            let stays = is_default && !by_default;
            if let Some(object) = option.as_object_mut()
                && !stays
            {
                object.shift_remove("isDefault");
            }
            if by_default && option["id"] == "xhigh" {
                option["isDefault"] = true.into();
            }
            Some(option)
        })
        .collect();
    effort["options"] = options.into();
    if effort["currentValue"] == "ultracode" {
        effort["currentValue"] = "xhigh".into();
    }
    let mut toggle = json!({"id": "ultracode", "label": "Ultracode", "type": "boolean"});
    if by_default {
        toggle["currentValue"] = true.into();
    }
    descriptors.insert(at + 1, toggle);
    descriptors
}

/// A profile's capabilities as a model lists them: a model with an ultracode
/// effort gets the switch, and keeps nothing else.
fn capabilities(profile: &ModelCapabilities) -> Option<Value> {
    let value = serde_json::to_value(profile).ok()?;
    let Some(descriptors) = value["optionDescriptors"].as_array() else {
        return Some(value);
    };
    let toggled = with_ultracode_toggle(descriptors.clone());
    Some(match toggled == *descriptors {
        true => value,
        false => json!({"optionDescriptors": toggled}),
    })
}

/// Whether slugs are unique and what is named exists, and Claude's models if
/// `provider` is Claude's.
fn refers_to_what_it_has(provider: &Provider) -> bool {
    let mut slugs = HashSet::new();
    let models = provider.models.iter().all(|model| {
        slugs.insert(model.slug.as_str())
            && model
                .profile
                .as_ref()
                .is_none_or(|profile| provider.profiles.contains_key(profile.as_str()))
    });
    let chat = provider.defaults.as_ref().and_then(|d| d.chat.as_ref());
    models && chat.is_none_or(|chat| slugs.contains(chat.as_str()))
}

fn claude(provider: &Provider) -> Option<Vec<Listed>> {
    // Every profile has to read, also one no model names.
    let runtimes: HashMap<&str, Runtime> = provider
        .profiles
        .iter()
        .map(|(name, profile)| Some((name.as_str(), runtime(profile.adapter.as_ref())?)))
        .collect::<Option<_>>()?;
    let chat = provider.defaults.as_ref().and_then(|d| d.chat.as_ref());
    let text = |value: &TrimmedNonEmptyString| value.as_str().to_owned();
    provider
        .models
        .iter()
        .map(|model| {
            let versions = ModelAdapter::read(model.adapter.as_ref())?;
            let name = model.profile.as_ref().map(|profile| profile.as_str());
            let offered = name
                .and_then(|name| provider.profiles.get(name))
                .and_then(|profile| profile.capabilities.as_ref());
            let capabilities = match offered {
                Some(offered) => Some(capabilities(offered)?),
                None => None,
            };
            Some(Listed {
                slug: text(&model.slug),
                name: text(&model.name),
                short_name: model.short_name.as_ref().map(text),
                sub_provider: model.sub_provider.as_ref().map(text),
                aliases: model
                    .aliases
                    .as_ref()
                    .map(|aliases| aliases.iter().map(text).collect()),
                is_default: chat.is_some_and(|chat| chat.as_str() == model.slug.as_str()),
                is_legacy: model.status == Status::Legacy,
                released_at: model.released_at.clone(),
                min_version: versions.min_version.as_ref().map(text),
                max_version_exclusive: versions.max_version_exclusive.as_ref().map(text),
                capabilities,
                runtime: name
                    .and_then(|name| runtimes.get(name).cloned())
                    .unwrap_or_default(),
            })
        })
        .collect()
}

/// Reads a manifest, or nothing of it.
#[must_use]
pub fn decode(value: &Value) -> Option<Manifest> {
    let envelope = value
        .is_object()
        .then(|| Envelope::deserialize(value).ok())??;
    let policies = envelope.compatibility.unwrap_or_default();
    let providers = envelope.providers.unwrap_or_default();
    if envelope.version != 1.0
        || !policies.iter().all(Policy::reads)
        || !providers.values().all(refers_to_what_it_has)
    {
        return None;
    }
    let claude = match providers.get("claudeAgent") {
        Some(provider) => Some(claude(provider)?),
        None => None,
    };
    let updated_at_ms = envelope
        .updated_at
        .as_deref()
        .and_then(DateTimeUtc::parse)
        .map_or(0, DateTimeUtc::millis);
    Some(Manifest {
        updated_at_ms,
        updated_at: envelope.updated_at,
        claude,
        policies,
    })
}

/// The manifest of this build.
pub(crate) fn bundled() -> &'static std::sync::Arc<Manifest> {
    static MANIFEST: LazyLock<std::sync::Arc<Manifest>> = LazyLock::new(|| {
        let value = serde_json::from_str(BUNDLED).expect("the embedded manifest is upstream's");
        std::sync::Arc::new(decode(&value).expect("the embedded manifest is tested"))
    });
    &MANIFEST
}
