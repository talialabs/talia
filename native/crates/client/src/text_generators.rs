//! Text generators: model APIs that only write short text, such as thread titles. What the web
//! app's `TextGeneratorsSettings` and `textGenerators.ts` decide about them, and what is sent.

use crate::providers::Reference;
use serde_json::{Map, Value, json};
use url::Url;

use crate::providers::DRIVERS;

pub const LIST_MODELS: &str = "server.listTextGeneratorModels";
/// A driver the providers page does not offer to add, whose default instance has its name too.
const OTHER_DRIVER: &str = "acpRegistry";

/// A service that can be picked for a new generator.
#[derive(Debug, PartialEq, Eq)]
pub struct Preset {
    pub id: &'static str,
    pub label: &'static str,
    pub kind: &'static str,
    /// Empty for a custom server, whose address the user types.
    pub base_url: &'static str,
}

pub const PRESETS: [Preset; 4] = [
    Preset {
        id: "openai",
        label: "OpenAI",
        kind: "openaiCompatible",
        base_url: "https://api.openai.com/v1",
    },
    Preset {
        id: "openrouter",
        label: "OpenRouter",
        kind: "openaiCompatible",
        base_url: "https://openrouter.ai/api/v1",
    },
    Preset {
        id: "anthropic",
        label: "Anthropic",
        kind: "anthropic",
        base_url: "https://api.anthropic.com/v1",
    },
    Preset {
        id: "custom",
        label: "Custom (OpenAI-compatible)",
        kind: "openaiCompatible",
        base_url: "",
    },
];

#[must_use]
pub fn preset(id: &str) -> &'static Preset {
    PRESETS
        .iter()
        .find(|one| one.id == id)
        .unwrap_or(&PRESETS[0])
}

/// The texts a generator can write: the setting that holds the choice, and what it is for.
pub const TASKS: [(&str, &str); 3] = [
    (
        "textGenerationModelSelection",
        "Thread titles and other generated text",
    ),
    (
        "sourceControlWriterModelSelection",
        "Commit messages, pull requests, and branch names",
    ),
    (
        "speechPostProcessingModelSelection",
        "Voice transcript cleanup",
    ),
];

/// A saved generator, as the settings have it.
#[derive(Clone, PartialEq)]
pub struct Generator {
    pub id: String,
    /// The whole entry: the key in it is only a marker or a reference.
    pub entry: Map<String, Value>,
}

impl std::fmt::Debug for Generator {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Generator")
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

impl Generator {
    fn text(&self, field: &str) -> &str {
        self.entry.get(field).and_then(Value::as_str).unwrap_or("")
    }

    #[must_use]
    pub fn kind(&self) -> &str {
        self.text("kind")
    }

    #[must_use]
    pub fn label(&self) -> &str {
        self.text("label")
    }

    #[must_use]
    pub fn base_url(&self) -> &str {
        self.text("baseUrl")
    }

    #[must_use]
    pub fn enabled(&self) -> bool {
        self.entry.get("enabled") != Some(&Value::Bool(false))
    }

    /// The saved key as the settings show it: a marker, or where a secret is read from.
    #[must_use]
    pub fn key(&self) -> Value {
        self.entry
            .get("apiKey")
            .cloned()
            .unwrap_or_else(|| "".into())
    }

    /// Where the key is read from, when it is read from a secret provider.
    #[must_use]
    pub fn key_reference(&self) -> Option<Reference> {
        let held = self.entry.get("apiKey")?;
        held.get("provider").map(|_| Reference::read(held))
    }

    #[must_use]
    pub fn has_key(&self) -> bool {
        self.key() != ""
    }

    #[must_use]
    pub fn name(&self) -> String {
        display_name(self.label(), self.kind(), self.base_url())
    }

    /// The address without its scheme, for the row.
    #[must_use]
    pub fn address(&self) -> &str {
        let url = self.base_url();
        url.strip_prefix("https://")
            .or_else(|| url.strip_prefix("http://"))
            .unwrap_or(url)
    }
}

/// The generators of the settings, in their order.
#[must_use]
pub fn all(settings: &Value) -> Vec<Generator> {
    let Some(map) = settings["textGenerators"].as_object() else {
        return Vec::new();
    };
    map.iter()
        .filter_map(|(id, entry)| {
            Some(Generator {
                id: id.clone(),
                entry: entry.as_object()?.clone(),
            })
        })
        .collect()
}

/// The label, else the service's name, else the address's host.
#[must_use]
pub fn display_name(label: &str, kind: &str, base_url: &str) -> String {
    if !label.is_empty() {
        return label.to_owned();
    }
    if let Some(one) = PRESETS
        .iter()
        .find(|one| one.base_url == base_url && one.kind == kind)
    {
        return one.label.to_owned();
    }
    let Ok(url) = Url::parse(base_url) else {
        return base_url.to_owned();
    };
    let host = url.host_str().unwrap_or("");
    match url.port() {
        Some(port) => format!("{host}:{port}"),
        None => host.to_owned(),
    }
}

/// The service an address reaches.
#[must_use]
pub fn brand(kind: &str, base_url: &str) -> &'static str {
    if kind == "anthropic" {
        return "anthropic";
    }
    let url = Url::parse(base_url).ok();
    let host = url.as_ref().and_then(Url::host_str).unwrap_or("");
    if host == "openrouter.ai" || host.ends_with(".openrouter.ai") {
        return "openrouter";
    }
    if host == "api.openai.com" {
        return "openai";
    }
    if url.as_ref().and_then(Url::port) == Some(11434) || host.contains("ollama") {
        return "ollama";
    }
    "openaiCompatible"
}

/// Whether the form asks for the address: a preset knows its own.
#[must_use]
pub fn asks_address(saved: Option<&Generator>, preset: &Preset) -> bool {
    match saved {
        None => preset.id == "custom",
        Some(one) => !matches!(
            brand(one.kind(), one.base_url()),
            "openai" | "anthropic" | "openrouter"
        ),
    }
}

/// An id for a new generator: not that of an instance, of a driver's default instance or of
/// another generator.
#[must_use]
pub fn next_id(base: &str, settings: &Value, providers: &Value) -> String {
    let taken = |id: &str| {
        let named = |map: &str| {
            settings[map]
                .as_object()
                .is_some_and(|one| one.contains_key(id))
        };
        named("providerInstances")
            || named("textGenerators")
            || id == OTHER_DRIVER
            || DRIVERS.iter().any(|one| one.kind == id)
            || providers
                .as_array()
                .is_some_and(|all| all.iter().any(|one| one["instanceId"] == id))
    };
    let mut id = base.to_owned();
    let mut suffix = 2;
    while taken(&id) {
        id = format!("{base}-{suffix}");
        suffix += 1;
    }
    id
}

/// Whether an address can be saved: http or https, with no name, password, query or fragment.
fn address_stands(text: &str) -> bool {
    text.encode_utf16().count() <= 2048
        && Url::parse(text).is_ok_and(|url| {
            matches!(url.scheme(), "http" | "https")
                && url.username().is_empty()
                && url.password().is_none_or(str::is_empty)
                && url.query().is_none_or(str::is_empty)
                && url.fragment().is_none_or(str::is_empty)
        })
}

/// What JavaScript's `trim` takes away.
fn trimmed(text: &str) -> &str {
    text.trim_matches(|c: char| (c.is_whitespace() && c != '\u{85}') || c == '\u{feff}')
}

/// The entry the form would save, or `None` while it cannot be saved. `key` is what was typed, a
/// kept marker or reference, or nothing.
#[must_use]
pub fn entry(kind: &str, label: &str, base_url: &str, key: Value, enabled: bool) -> Option<Value> {
    let base_url = trimmed(base_url);
    if base_url.is_empty() || !address_stands(base_url) {
        return None;
    }
    let mut entry = Map::new();
    entry.insert("kind".to_owned(), kind.into());
    let label = trimmed(label);
    if !label.is_empty() {
        entry.insert("label".to_owned(), label.into());
    }
    entry.insert("baseUrl".to_owned(), base_url.into());
    let key = match key {
        Value::String(text) => trimmed(&text).into(),
        other => other,
    };
    entry.insert("apiKey".to_owned(), key);
    entry.insert("enabled".to_owned(), enabled.into());
    Some(Value::Object(entry))
}

fn patch(key: &str, value: Value) -> Value {
    json!({ "patch": { key: value } })
}

/// Saves a generator. One that stands already is only replaced while it exists, where the server
/// knows how (`textGeneratorUpdates`).
#[must_use]
pub fn save(id: &str, entry: Value, exists: bool, updates: bool) -> Value {
    let entry = if exists && updates {
        json!({ "update": entry })
    } else {
        entry
    };
    patch("textGenerators", json!({ id: entry }))
}

/// The row's switch.
#[must_use]
pub fn switch(one: &Generator, on: bool, updates: bool) -> Value {
    let mut entry = one.entry.clone();
    entry.insert("enabled".to_owned(), on.into());
    save(&one.id, Value::Object(entry), true, updates)
}

#[must_use]
pub fn remove(id: &str) -> Value {
    patch("textGenerators", json!({ id: null }))
}

/// Lists the models unsaved settings reach, to check them before saving.
#[must_use]
pub fn check(id: &str, entry: Value) -> Value {
    json!({ "id": id, "config": entry })
}

#[must_use]
pub fn list(id: &str) -> Value {
    json!({ "id": id })
}

/// Asks the API again, past the server's saved list.
#[must_use]
pub fn refresh(id: &str) -> Value {
    json!({ "id": id, "refresh": true })
}

/// Has the model answer a tiny prompt.
#[must_use]
pub fn test(id: &str, model: &str) -> Value {
    json!({ "id": id, "test": true, "model": model })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Model {
    pub id: String,
    pub name: String,
}

#[must_use]
pub fn models(answer: &Value) -> Vec<Model> {
    let Some(all) = answer["models"].as_array() else {
        return Vec::new();
    };
    all.iter()
        .filter_map(|one| {
            Some(Model {
                id: one["id"].as_str()?.to_owned(),
                name: one["name"].as_str()?.to_owned(),
            })
        })
        .collect()
}

/// The models whose id or name holds what was typed.
#[must_use]
pub fn search<'a>(models: &'a [Model], query: &str) -> Vec<&'a Model> {
    let needle = trimmed(query).to_lowercase();
    models
        .iter()
        .filter(|one| {
            needle.is_empty()
                || one.id.to_lowercase().contains(&needle)
                || one.name.to_lowercase().contains(&needle)
        })
        .collect()
}

/// The model a task uses, and whether it is its own choice: source control and voice follow the
/// text generation model until they have one.
#[must_use]
pub fn selection<'a>(settings: &'a Value, key: &str) -> (&'a Value, bool) {
    match &settings[key] {
        Value::Null => (&settings["textGenerationModelSelection"], false),
        own => (own, true),
    }
}

/// What picking a model for a task saves. The model that is used already keeps its options.
#[must_use]
pub fn pick(settings: &Value, key: &str, instance: &str, model: &str) -> Value {
    let (current, _) = selection(settings, key);
    let chosen = if current["instanceId"] == instance && current["model"] == model {
        current.clone()
    } else {
        json!({ "instanceId": instance, "model": model })
    };
    patch(key, chosen)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn expected() -> Value {
        let recorded = include_str!("../tests/upstream/expected/text_generators.json");
        serde_json::from_str(recorded).expect("recorded answers")
    }

    fn list<'a>(all: &'a Value, name: &str) -> &'a [Value] {
        let list = all[name].as_array().expect("a list");
        assert!(!list.is_empty(), "{name} is empty");
        list
    }

    fn word(value: &Value) -> &str {
        value.as_str().unwrap_or("")
    }

    #[test]
    fn the_services_and_tasks_are_the_web_apps() {
        let all = expected();
        let presets: Vec<Value> = PRESETS
            .iter()
            .map(|one| {
                json!({"id": one.id, "label": one.label, "kind": one.kind, "baseUrl": one.base_url})
            })
            .collect();
        assert_eq!(Value::from(presets), all["presets"]);
        let tasks: Vec<Value> = TASKS
            .iter()
            .map(|(key, label)| json!({"key": key, "label": label}))
            .collect();
        assert_eq!(Value::from(tasks), all["tasks"]);
        let mut ours: Vec<&str> = DRIVERS.iter().map(|one| one.kind).collect();
        ours.push(OTHER_DRIVER);
        let mut theirs: Vec<&str> = list(&all, "drivers").iter().map(word).collect();
        ours.sort_unstable();
        theirs.sort_unstable();
        assert_eq!(ours, theirs);
    }

    #[test]
    fn a_saved_generator_reads_as_in_the_web_app() {
        for case in list(&expected(), "saved") {
            let entry = case["config"].as_object().expect("an entry").clone();
            let one = Generator {
                id: "one".to_owned(),
                entry,
            };
            let at = one.base_url();
            assert_eq!(one.name(), word(&case["name"]), "{at}");
            assert_eq!(brand(one.kind(), at), word(&case["brand"]), "{at}");
            assert_eq!(
                asks_address(Some(&one), &PRESETS[0]),
                case["asks"] == true,
                "{at}"
            );
            assert_eq!(one.address(), word(&case["address"]), "{at}");
        }
    }

    #[test]
    fn a_form_can_be_saved_when_the_web_app_can() {
        for case in list(&expected(), "forms") {
            let typed = &case["typed"];
            let ours = entry(
                word(&typed["kind"]),
                word(&typed["label"]),
                word(&typed["baseUrl"]),
                typed["apiKey"].clone(),
                typed["enabled"] == true,
            );
            assert_eq!(
                ours.unwrap_or(Value::Null),
                case["entry"],
                "{}",
                typed["baseUrl"]
            );
        }
    }

    #[test]
    fn ids_searches_and_picks_are_the_web_apps() {
        let all = expected();
        for case in list(&all, "ids") {
            let ours = next_id(word(&case["base"]), &case["settings"], &case["providers"]);
            assert_eq!(ours, word(&case["id"]), "{case}");
        }
        let held = models(&json!({ "models": all["models"] }));
        assert_eq!(held.len(), 3);
        for case in list(&all, "searches") {
            let left: Vec<&str> = search(&held, word(&case["query"]))
                .iter()
                .map(|one| one.id.as_str())
                .collect();
            let theirs: Vec<&str> = list_or_none(&case["left"]);
            assert_eq!(left, theirs, "{}", case["query"]);
        }
        for case in list(&all, "picks") {
            let key = word(&case["key"]);
            let (_, own) = selection(&case["own"], key);
            assert_eq!(!own, case["follows"] == true, "{case}");
            let ours = pick(
                &case["own"],
                key,
                word(&case["instance"]),
                word(&case["model"]),
            );
            assert_eq!(ours, json!({ "patch": case["patch"] }), "{case}");
        }
    }

    fn list_or_none(value: &Value) -> Vec<&str> {
        value.as_array().expect("a list").iter().map(word).collect()
    }

    #[test]
    fn a_standing_generator_is_replaced_only_while_it_stands() {
        let entry = json!({"kind": "anthropic", "baseUrl": "https://a.example", "enabled": true});
        assert_eq!(
            save("one", entry.clone(), false, true),
            json!({"patch": {"textGenerators": {"one": entry}}})
        );
        assert_eq!(
            save("one", entry.clone(), true, true),
            json!({"patch": {"textGenerators": {"one": {"update": entry}}}})
        );
        assert_eq!(
            save("one", entry.clone(), true, false),
            json!({"patch": {"textGenerators": {"one": entry}}})
        );
        assert_eq!(
            remove("one"),
            json!({"patch": {"textGenerators": {"one": null}}})
        );
    }
}
