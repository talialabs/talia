//! Providers: several accounts, keys and variables, models, installing and updating: the requests,
//! and what their answers mean. So far: the instances, their configuration and their variables, as
//! the web app's `AddProviderInstanceDialog`, `ProviderInstanceCard` and `ProviderSettingsPanel`
//! make them. A provider instance is one entry of `providerInstances` in the server's settings,
//! and changing it sends that whole entry.

mod reference;

use std::collections::BTreeSet;

use serde_json::{Map, Value, json};

use crate::settings::Config;
pub use reference::{
    CANNOT_CHECK, Reference, Source, can_check, check, config_reference, failure, invalid_words,
    may_check, parse, placeholder, set_config_reference, set_reference, sources,
};

/// How a field of a driver's configuration is typed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Control {
    Text,
    /// Kept in the server's secret store: what was saved arrives redacted and is never shown.
    Secret,
    /// The first is what an unset one shows and acts as.
    Select(&'static [(&'static str, &'static str)]),
}

/// A field of a driver's configuration (the schemas' `providerSettingsForm`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Field {
    pub key: &'static str,
    pub label: &'static str,
    pub about: &'static str,
    pub placeholder: &'static str,
    pub control: Control,
    /// An empty one is stored empty instead of left out.
    pub keep_empty: bool,
    /// Offered only while `.0` is one of `.1`, or while something is set.
    pub when: Option<(&'static str, &'static [&'static str])>,
}

const fn field(
    key: &'static str,
    label: &'static str,
    about: &'static str,
    placeholder: &'static str,
) -> Field {
    Field {
        key,
        label,
        about,
        placeholder,
        control: Control::Text,
        keep_empty: false,
        when: None,
    }
}

/// A variable a driver asks for by name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EnvField {
    pub name: &'static str,
    pub label: &'static str,
    pub about: &'static str,
    pub placeholder: &'static str,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Driver {
    pub kind: &'static str,
    pub label: &'static str,
    /// Offered up front; the others are under "Show more".
    pub featured: bool,
    pub badge: Option<&'static str>,
    /// Off until somebody turns it on.
    pub off_by_default: bool,
    pub fields: &'static [Field],
    /// All of them are secrets.
    pub env: &'static [EnvField],
}

const CLAUDE_IDLE: &[(&str, &str)] = &[
    ("default", "Use default"),
    ("onReturn", "When you return"),
    ("beforeCacheExpires", "Before the cache expires (beta)"),
    ("off", "Never"),
];

const ANTIGRAVITY_SIGN_IN: &[(&str, &str)] = &[
    ("oauth-personal", "Google account"),
    ("oauth-business", "Gemini Enterprise"),
    ("gemini-api-key", "Gemini API key"),
    ("agent-platform", "Agent Platform (Vertex AI)"),
];

const GCP: Option<(&str, &[&str])> = Some(("authMethod", &["oauth-business", "agent-platform"]));

/// The driver of an agent found in the ACP Registry. It is not offered beside the others: the
/// wizard's search picks the agent.
pub const REGISTRY: Driver = Driver {
    kind: crate::acp_registry::DRIVER,
    label: "ACP Registry",
    featured: false,
    badge: None,
    off_by_default: false,
    fields: &[
        Field {
            control: Control::Select(&[("registry", "ACP Registry"), ("local", "Local command")]),
            ..field("source", "ACP source", "", "")
        },
        Field {
            keep_empty: true,
            ..field(
                "agentId",
                "Registry agent ID",
                "Agent identifier from the official ACP Registry, for example 'devin'.",
                "devin",
            )
        },
        field(
            "commandPath",
            "Executable override",
            "Executable on this environment. For registry agents, this overrides the distribution executable while keeping its arguments and environment.",
            "Registry default",
        ),
        field(
            "authMethodId",
            "Authentication method",
            "Optional ACP authentication method ID. By default, the first agent-managed method is selected.",
            "auto",
        ),
    ],
    env: &[],
};

/// The one field besides the source that an agent run as a local command has.
const LOCAL_COMMAND: Field = field(
    "commandPath",
    "Executable",
    "Executable name or path on this environment.",
    "e.g. dsh",
);

/// Whether the entry runs an installed program instead of an agent of the registry.
#[must_use]
pub fn is_local(driver: &Driver, entry: &Map<String, Value>) -> bool {
    driver.kind == REGISTRY.kind && config_value(entry, "source") == "local"
}

/// The arguments of a local command, in launch order.
#[must_use]
pub fn arguments(entry: &Map<String, Value>) -> Vec<String> {
    let config = entry.get("config").and_then(Value::as_object);
    let list = config.and_then(|one| one.get("commandArgs")?.as_array());
    let text = |one: &Value| one.as_str().unwrap_or_default().to_owned();
    list.map_or_else(Vec::new, |list| list.iter().map(text).collect())
}

/// Puts the arguments into the configuration, each as it was typed.
pub fn set_arguments(entry: &mut Map<String, Value>, arguments: Vec<String>) {
    let had = entry
        .get("config")
        .is_some_and(|config| config.get("commandArgs").is_some());
    if arguments.is_empty() && !had {
        return;
    }
    let config = entry
        .entry("config")
        .or_insert_with(|| Value::Object(Map::new()));
    if let Some(config) = config.as_object_mut() {
        config.insert("commandArgs".to_owned(), arguments.into());
    }
}

/// The web app's `providerClients`, in its order, without the ACP Registry's ([`REGISTRY`]).
pub const DRIVERS: &[Driver] = &[
    Driver {
        kind: "codex",
        label: "Codex",
        featured: true,
        badge: None,
        off_by_default: false,
        fields: &[
            field(
                "binaryPath",
                "Binary path",
                "Path to the Codex binary used by this instance.",
                "codex",
            ),
            field(
                "homePath",
                "CODEX_HOME path",
                "Custom Codex home and config directory.",
                "~/.codex",
            ),
            field(
                "shadowHomePath",
                "Shadow home path",
                "Account-specific Codex home. Keeps auth.json separate while sharing state from CODEX_HOME.",
                "~/.codex-personal",
            ),
            field(
                "launchArgs",
                "Launch arguments",
                "Additional CLI arguments passed to codex app-server on session start.",
                "",
            ),
        ],
        env: &[],
    },
    Driver {
        kind: "claudeAgent",
        label: "Claude",
        featured: true,
        badge: None,
        off_by_default: false,
        fields: &[
            field(
                "binaryPath",
                "Binary path",
                "Path to the Claude binary used by this instance.",
                "claude",
            ),
            field(
                "homePath",
                "CLAUDE_CONFIG_DIR path",
                "Custom Claude home and config directory. Keeps .claude.json and .claude separate.",
                "~/.claude",
            ),
            field(
                "autoCompactWindow",
                "Auto-compact after",
                "Compact after 100,000 to 1,000,000 tokens. Leave empty to use Claude's default.",
                "e.g. 300000",
            ),
            Field {
                control: Control::Select(CLAUDE_IDLE),
                ..field(
                    "idleCompaction",
                    "Compact idle threads",
                    "When to compact an idle thread over 200,000 tokens: after you return, just before its prompt cache expires, or never. Overrides the default in Providers > Advanced.",
                    "",
                )
            },
            field(
                "launchArgs",
                "Launch arguments",
                "Additional CLI arguments passed on session start.",
                "e.g. --chrome",
            ),
        ],
        env: &[],
    },
    Driver {
        kind: "cursor",
        label: "Grok Build",
        featured: true,
        badge: None,
        off_by_default: true,
        fields: &[],
        env: &[EnvField {
            name: "CURSOR_API_KEY",
            label: "Grok Build API key",
            about: "Optional. Overrides browser sign-in for this provider.",
            placeholder: "Paste API key",
        }],
    },
    Driver {
        kind: "fx",
        label: "fx",
        featured: false,
        badge: None,
        off_by_default: true,
        fields: &[field(
            "binaryPath",
            "Binary path",
            "Path to the fx binary. All fx instances on this machine share its fx login.",
            "fx",
        )],
        env: &[],
    },
    Driver {
        kind: "opencode",
        label: "OpenCode",
        featured: true,
        badge: None,
        off_by_default: true,
        fields: &[
            field(
                "binaryPath",
                "Binary path",
                "Path to the OpenCode binary.",
                "opencode",
            ),
            field(
                "serverUrl",
                "Server URL",
                "Leave blank to let talia spawn the server when needed.",
                "http://127.0.0.1:4096",
            ),
            Field {
                control: Control::Secret,
                ..field(
                    "serverPassword",
                    "Server password",
                    "Stored separately on the host.",
                    "Optional",
                )
            },
        ],
        env: &[],
    },
    Driver {
        kind: "antigravity",
        label: "Antigravity",
        featured: true,
        badge: None,
        off_by_default: true,
        fields: &[
            Field {
                control: Control::Select(ANTIGRAVITY_SIGN_IN),
                ..field(
                    "authMethod",
                    "Sign-in method",
                    "Google account and Gemini Enterprise use your existing plan. Gemini API key and Agent Platform charge per use to your key or Google Cloud project.",
                    "",
                )
            },
            Field {
                control: Control::Secret,
                when: Some(("authMethod", &["gemini-api-key", "agent-platform"])),
                ..field(
                    "apiKey",
                    "API key",
                    "Gemini or Vertex AI express key. Stored separately on the host.",
                    "Optional",
                )
            },
            Field {
                when: GCP,
                ..field(
                    "gcpProject",
                    "GCP project",
                    "Required for Gemini Enterprise. Agent Platform uses it when no API key is set.",
                    "my-project-id",
                )
            },
            Field {
                when: GCP,
                ..field(
                    "gcpLocation",
                    "GCP location",
                    "Region for Gemini Enterprise or Agent Platform.",
                    "us-central1",
                )
            },
            Field {
                keep_empty: true,
                ..field(
                    "binaryPath",
                    "Binary path",
                    "Custom ACP executable. Leave empty to select automatically.",
                    "Automatic",
                )
            },
        ],
        env: &[],
    },
    Driver {
        kind: "kiro",
        label: "Kiro",
        featured: false,
        badge: Some("Early Access"),
        off_by_default: true,
        fields: &[field(
            "binaryPath",
            "Binary path",
            "Path to the Kiro CLI binary.",
            "kiro-cli",
        )],
        env: &[EnvField {
            name: "KIRO_API_KEY",
            label: "Kiro API key",
            about: "Optional. Signs in without `kiro-cli login` (Kiro Pro and above).",
            placeholder: "Paste API key",
        }],
    },
    Driver {
        kind: "muse",
        label: "Muse Code",
        featured: true,
        badge: None,
        off_by_default: true,
        fields: &[field(
            "binaryPath",
            "Binary path",
            "Path to the Muse Code binary on this environment. Sign in with muse login on that host.",
            "muse",
        )],
        env: &[],
    },
    Driver {
        kind: "pi",
        label: "Pi",
        featured: true,
        badge: None,
        off_by_default: true,
        fields: &[
            field(
                "binaryPath",
                "Binary path",
                "Path to the Pi coding agent binary.",
                "pi",
            ),
            field(
                "launchArgs",
                "Launch arguments",
                "Additional CLI arguments passed to pi --mode rpc on session start.",
                "",
            ),
        ],
        env: &[],
    },
];

#[must_use]
pub fn driver(kind: &str) -> Option<&'static Driver> {
    DRIVERS
        .iter()
        .chain([&REGISTRY])
        .find(|one| one.kind == kind)
}

fn string<'a>(object: &'a Map<String, Value>, key: &str) -> &'a str {
    object.get(key).and_then(Value::as_str).unwrap_or_default()
}

/// A field of an entry's configuration as text.
#[must_use]
pub fn config_value<'a>(entry: &'a Map<String, Value>, key: &str) -> &'a str {
    let config = entry.get("config").and_then(Value::as_object);
    config.map_or("", |config| match config.get(key) {
        // Read from a secret provider: there is a value, and it is not text that was typed.
        Some(Value::Object(held)) if held.contains_key("provider") => REDACTED,
        _ => string(config, key),
    })
}

/// What a select shows: the value, or its first.
#[must_use]
pub fn selected<'a>(entry: &'a Map<String, Value>, field: &Field) -> &'a str {
    let value = config_value(entry, field.key);
    match field.control {
        Control::Select(options) if value.is_empty() => options.first().map_or("", |one| one.0),
        _ => value,
    }
}

/// The fields the driver's form has for this entry.
#[must_use]
pub fn visible(driver: &'static Driver, entry: &Map<String, Value>) -> Vec<&'static Field> {
    let shown = |field: &&'static Field| {
        let Some((key, values)) = field.when else {
            return true;
        };
        let other = driver.fields.iter().find(|one| one.key == key);
        !config_value(entry, field.key).is_empty()
            || other.is_some_and(|other| values.contains(&selected(entry, other)))
    };
    if is_local(driver, entry) {
        let source = driver.fields.iter().find(|one| one.key == "source");
        return source.into_iter().chain([&LOCAL_COMMAND]).collect();
    }
    driver.fields.iter().filter(shown).collect()
}

/// Puts a field into the configuration, as `nextProviderConfigWithFieldValue`: an empty one is left
/// out, and so is a select's first choice and a configuration with nothing in it.
pub fn set_field(entry: &mut Map<String, Value>, field: &Field, value: &str) {
    let mut config = match entry.remove("config") {
        Some(Value::Object(config)) => config,
        _ => Map::new(),
    };
    let value = value.trim();
    let default = matches!(field.control, Control::Select(options)
        if options.first().is_some_and(|one| one.0 == value));
    if (value.is_empty() || default) && !field.keep_empty {
        config.remove(field.key);
    } else if field.key != "autoCompactWindow" || is_window(value) {
        // A window that is none leaves the saved one.
        config.insert(field.key.to_owned(), value.into());
    }
    if !config.is_empty() {
        entry.insert("config".to_owned(), config.into());
    }
}

/// `CLAUDE_AUTO_COMPACT_WINDOW_PATTERN`: 100,000 to 1,000,000.
#[must_use]
pub fn is_window(value: &str) -> bool {
    let digits = value.bytes().all(|one| one.is_ascii_digit()) && !value.starts_with('0');
    value.is_empty() || value == "1000000" || (value.len() == 6 && digits)
}

/// `normalizeProviderAccentColor`.
#[must_use]
pub fn accent(value: &str) -> Option<&str> {
    let value = value.trim();
    let hex = value.strip_prefix('#')?;
    (hex.len() == 6 && hex.bytes().all(|one| one.is_ascii_hexdigit())).then_some(value)
}

fn set_text(entry: &mut Map<String, Value>, key: &str, value: Option<&str>) {
    match value {
        Some(value) => entry.insert(key.to_owned(), value.into()),
        None => entry.remove(key),
    };
}

pub fn set_name(entry: &mut Map<String, Value>, name: &str) {
    let name = name.trim();
    set_text(entry, "displayName", (!name.is_empty()).then_some(name));
}

/// `value` empty takes the colour away; one that is no colour changes nothing and is false.
pub fn set_accent(entry: &mut Map<String, Value>, value: &str) -> bool {
    let colour = accent(value);
    if colour.is_none() && !value.trim().is_empty() {
        return false;
    }
    set_text(entry, "accentColor", colour);
    true
}

/// What the web app calls an instance in its questions.
#[must_use]
pub fn instance_name(entry: &Map<String, Value>) -> String {
    let name = string(entry, "displayName").trim();
    let kind = string(entry, "driver");
    if !name.is_empty() {
        return name.to_owned();
    }
    driver(kind).map_or(kind, |one| one.label).to_owned()
}

/// The entry of an instance as the settings keep it; a driver's own has none until it is changed.
#[must_use]
pub fn entry(config: &Config, instance: &str, kind: &str) -> Map<String, Value> {
    match &config.settings()["providerInstances"][instance] {
        Value::Object(entry) => entry.clone(),
        _ => Map::from_iter([("driver".to_owned(), kind.into())]),
    }
}

/// Whether the settings have an entry of their own for this instance.
#[must_use]
pub fn is_saved(config: &Config, instance: &str) -> bool {
    config.settings()["providerInstances"][instance].is_object()
}

/// The ids that are taken. The two that run before anything is configured always are.
#[must_use]
pub fn taken(config: &Config) -> BTreeSet<String> {
    let saved = config.settings()["providerInstances"].as_object();
    let saved = saved.into_iter().flat_map(Map::keys).cloned();
    saved
        .chain(["codex".to_owned(), "claudeAgent".to_owned()])
        .collect()
}

/// `deriveInstanceId`: the driver and the label as a word.
pub(crate) fn slug(label: &str) -> String {
    let mut words = String::new();
    for one in label.trim().to_lowercase().chars() {
        if one.is_ascii_lowercase() || one.is_ascii_digit() {
            words.push(one);
        } else if !words.ends_with('_') {
            words.push('_');
        }
    }
    words.trim_matches('_').chars().take(48).collect()
}

/// The id offered for a new instance: `claude_work`, or with a number when that is taken.
#[must_use]
pub fn offered_id(driver: &Driver, label: &str, taken: &BTreeSet<String>) -> String {
    let word = slug(label);
    let base = if label == driver.label || word.is_empty() {
        // The web app keeps the registry's own name free.
        if driver.kind == REGISTRY.kind {
            format!("{}_custom", driver.kind)
        } else {
            driver.kind.to_owned()
        }
    } else {
        format!("{}_{word}", driver.kind)
    };
    free(base, taken)
}

/// `base`, or `base` with the first number that no instance has.
pub(crate) fn free(base: String, taken: &BTreeSet<String>) -> String {
    if !taken.contains(&base) {
        return base;
    }
    (2..)
        .map(|number| {
            let suffix = format!("_{number}");
            let kept: String = base.chars().take(64 - suffix.len()).collect();
            format!("{kept}{suffix}")
        })
        .find(|one| !taken.contains(one))
        .unwrap_or(base)
}

/// Why an id cannot be used.
#[must_use]
pub fn id_error(id: &str, taken: &BTreeSet<String>) -> Option<String> {
    let mut letters = id.chars();
    let pattern = letters.next().is_some_and(|one| one.is_ascii_alphabetic())
        && letters.all(|one| one.is_ascii_alphanumeric() || one == '_' || one == '-');
    if id.is_empty() {
        Some("Instance ID is required.".to_owned())
    } else if id.len() > 64 {
        Some("Instance ID must be 64 characters or fewer.".to_owned())
    } else if !pattern {
        Some(
            "Instance ID must start with a letter and use only letters, digits, '-', or '_'."
                .to_owned(),
        )
    } else if taken.contains(id) {
        Some(format!("An instance named '{id}' already exists."))
    } else {
        None
    }
}

/// The entry of a new instance, as the wizard saves it.
#[must_use]
pub fn new_entry(
    driver: &Driver,
    name: &str,
    colour: &str,
    fields: &[(&'static Field, String)],
) -> Map<String, Value> {
    let mut entry = Map::from_iter([
        ("driver".to_owned(), driver.kind.into()),
        ("enabled".to_owned(), true.into()),
    ]);
    set_name(&mut entry, name);
    set_accent(&mut entry, colour);
    for (field, value) in fields {
        set_field(&mut entry, field, value);
    }
    // A new Codex instance uses the CLI that is there.
    if driver.kind == "codex" {
        let config = entry
            .entry("config")
            .or_insert_with(|| Value::Object(Map::new()));
        config["setupMode"] = "existing".into();
    }
    entry
}

fn mutation(operation: &str, instance: &str, entry: Option<Map<String, Value>>) -> Value {
    let mut mutation = json!({"operation": operation, "instanceId": instance});
    if let Some(entry) = entry {
        mutation["instance"] = entry.into();
    }
    mutation
}

/// The payload of [`crate::settings::UPDATE`] that adds an instance; the server refuses a taken id.
#[must_use]
pub fn create(instance: &str, entry: Map<String, Value>) -> Value {
    json!({"patch": {}, "providerInstanceMutation": mutation("create", instance, Some(entry))})
}

#[must_use]
pub fn upsert(instance: &str, entry: Map<String, Value>) -> Value {
    json!({"patch": {}, "providerInstanceMutation": mutation("upsert", instance, Some(entry))})
}

/// Takes an instance's entry away: a custom one is gone, a driver's own is as new.
#[must_use]
pub fn remove(instance: &str) -> Value {
    json!({"patch": {}, "providerInstanceMutation": mutation("remove", instance, None)})
}

/// Six dots, as the server writes a secret it keeps.
pub const REDACTED: &str = "\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}";

/// An entry as the server will have it: what was typed as a secret is only said to be there. For
/// keeping what was sent until the server has answered.
#[must_use]
pub fn redacted(entry: &Map<String, Value>) -> Map<String, Value> {
    let mut entry = entry.clone();
    let kind = string(&entry, "driver").to_owned();
    if let Some(variables) = entry.get_mut("environment").and_then(Value::as_array_mut) {
        for variable in variables.iter_mut().filter_map(Value::as_object_mut) {
            let typed = !string(variable, "value").is_empty();
            if typed && variable.get("sensitive") == Some(&Value::Bool(true)) {
                variable.insert("value".to_owned(), "".into());
                variable.insert("valueRedacted".to_owned(), true.into());
            }
        }
    }
    let fields = driver(&kind).map_or(&[] as &[Field], |one| one.fields);
    let secrets = fields.iter().filter(|one| one.control == Control::Secret);
    if let Some(config) = entry.get_mut("config").and_then(Value::as_object_mut) {
        for field in secrets {
            if !string(config, field.key).is_empty() {
                config.insert(field.key.to_owned(), REDACTED.into());
            }
        }
    }
    entry
}

/// The secrets typed into an entry that is about to be sent, so that a refusal that repeats one is
/// not shown.
#[must_use]
pub fn typed_secrets(entry: &Map<String, Value>) -> Vec<String> {
    let mut all: Vec<String> = variables(entry, &[])
        .into_iter()
        .filter(|one| one.sensitive)
        .map(|one| one.value)
        .collect();
    let kind = string(entry, "driver");
    let fields = driver(kind).map_or(&[] as &[Field], |one| one.fields);
    let secrets = fields.iter().filter(|one| one.control == Control::Secret);
    all.extend(secrets.map(|field| config_value(entry, field.key).to_owned()));
    all.retain(|one| !one.is_empty() && one != REDACTED);
    all
}

/// A server's words for a change that did not happen, without any of those secrets.
#[must_use]
pub fn refusal_words(words: &str, secrets: &[String]) -> String {
    // As it is, as JSON writes it, and as JSON writes that: a server may answer with the request
    // it was sent, which may be a string of its own answer.
    let written = |text: &str| {
        let quoted = Value::from(text).to_string();
        quoted[1..quoted.len() - 1].to_owned()
    };
    let repeats = |one: &String| {
        let once = written(one);
        let twice = written(&once);
        [one, &once, &twice]
            .iter()
            .any(|form| words.contains(form.as_str()))
    };
    if secrets.iter().any(repeats) {
        "The settings update failed.".to_owned()
    } else {
        words.to_owned()
    }
}

/// One variable of an instance.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Variable {
    pub name: String,
    /// Empty for one whose value the server keeps to itself.
    pub value: String,
    pub sensitive: bool,
    /// The server has a value and will not say it.
    pub saved_secret: bool,
    /// Where it is read from, when it is not a value of its own.
    pub from: Option<Reference>,
}

/// The variables of an entry, those a driver asks for by name left out when `without` names them.
#[must_use]
pub fn variables(entry: &Map<String, Value>, without: &[EnvField]) -> Vec<Variable> {
    let list = entry.get("environment").and_then(Value::as_array);
    let list = list.into_iter().flatten().filter_map(Value::as_object);
    let list = list.filter(|one| {
        !without
            .iter()
            .any(|field| field.name == string(one, "name"))
    });
    list.map(|one| {
        let secret = one.get("secret");
        Variable {
            name: string(one, "name").to_owned(),
            value: string(one, "value").to_owned(),
            sensitive: one.get("sensitive") == Some(&Value::Bool(true)),
            saved_secret: one.get("valueRedacted") == Some(&Value::Bool(true)),
            from: secret.map(Reference::read),
        }
    })
    .collect()
}

/// One variable of an entry by name.
#[must_use]
pub fn variable(entry: &Map<String, Value>, name: &str) -> Option<Variable> {
    variables(entry, &[])
        .into_iter()
        .find(|one| one.name == name)
}

fn saved_of<'a>(entry: &'a Map<String, Value>, name: &str) -> Option<&'a Value> {
    let list = entry.get("environment").and_then(Value::as_array)?;
    list.iter().find(|one| one["name"] == name)
}

/// What one row of the variables' editor says. Not `Debug`: a value may be a secret.
#[derive(Clone, PartialEq, Eq)]
pub struct Row {
    /// The name it was saved under, when it was.
    pub saved: Option<String>,
    pub name: String,
    /// What was typed; `None` keeps what is saved.
    pub value: Option<String>,
    /// Read from a secret provider, instead of a value.
    pub from: Option<Reference>,
    pub sensitive: bool,
}

#[must_use]
pub fn is_name(name: &str) -> bool {
    let mut letters = name.chars();
    letters
        .next()
        .is_some_and(|one| one.is_ascii_alphabetic() || one == '_')
        && letters.all(|one| one.is_ascii_alphanumeric() || one == '_')
}

/// A row that holds back every edit of the variables: a bad name, or a secret without one. A blank
/// one is only skipped.
#[must_use]
pub fn blocks(row: &Row) -> bool {
    let name = row.name.trim();
    !is_name(name)
        && (!name.is_empty()
            || row.value.as_deref().is_some_and(|value| !value.is_empty())
            || !row.sensitive
            || row.from.is_some()
            || row.saved.is_some())
}

/// Puts the rows into the entry, beside the variables the driver asks for by name (`keep`). False
/// when a row holds it back.
pub fn set_variables(entry: &mut Map<String, Value>, keep: &[EnvField], rows: &[Row]) -> bool {
    if rows.iter().any(blocks) {
        return false;
    }
    let before = entry.clone();
    let list = before.get("environment").and_then(Value::as_array);
    let mut all: Vec<Value> = list
        .into_iter()
        .flatten()
        .filter(|one| keep.iter().any(|field| one["name"] == field.name))
        .cloned()
        .collect();
    for row in rows {
        let name = row.name.trim();
        if !is_name(name) {
            continue;
        }
        let saved = row
            .saved
            .as_deref()
            .and_then(|name| saved_of(&before, name));
        if let Some(from) = &row.from {
            all.push(from.variable(name));
            continue;
        }
        let one = match (&row.value, saved) {
            // Untouched: as it was, a secret the server keeps included.
            (None, Some(saved)) => {
                let mut one = saved.clone();
                one["name"] = name.into();
                one["sensitive"] = row.sensitive.into();
                one
            }
            (value, _) => json!({
                "name": name,
                "value": value.clone().unwrap_or_default(),
                "sensitive": row.sensitive,
            }),
        };
        all.push(one);
    }
    if all.is_empty() {
        entry.remove("environment");
    } else {
        entry.insert("environment".to_owned(), all.into());
    }
    true
}

/// Puts a variable a driver asks for, as `nextProviderEnvironmentWithFieldValue`; empty takes it
/// away.
pub fn set_env(entry: &mut Map<String, Value>, field: &EnvField, value: &str) {
    let value = value.trim();
    let mut all = match entry.remove("environment") {
        Some(Value::Array(all)) => all,
        _ => Vec::new(),
    };
    let new = json!({"name": field.name, "value": value, "sensitive": true});
    let at = all.iter().position(|one| one["name"] == field.name);
    match (at, value.is_empty()) {
        (Some(at), true) => {
            all.remove(at);
        }
        (Some(at), false) => all[at] = new,
        (None, false) => all.push(new),
        (None, true) => {}
    }
    if !all.is_empty() {
        entry.insert("environment".to_owned(), all.into());
    }
}

/// What `mine` changed of `base`, made on `theirs`: a change that waited for the answer to another
/// one, on the entry the server turned out to have. A value the server was only said to keep, and
/// has not, is left out.
#[must_use]
pub fn rebase(
    base: &Map<String, Value>,
    mine: &Map<String, Value>,
    theirs: &Map<String, Value>,
) -> Map<String, Value> {
    let mut entry = theirs.clone();
    apply(&mut entry, base, mine, &["config", "environment"]);

    let part = |of: &Map<String, Value>| match of.get("config") {
        Some(Value::Object(config)) => config.clone(),
        _ => Map::new(),
    };
    let mut config = part(&entry);
    apply(&mut config, &part(base), &part(mine), &[]);
    if config.is_empty() {
        entry.remove("config");
    } else {
        entry.insert("config".to_owned(), config.into());
    }

    let list = |of: &Map<String, Value>| {
        let all = of.get("environment").and_then(Value::as_array);
        all.cloned().unwrap_or_default()
    };
    let named = |all: &[Value], name: &Value| all.iter().position(|one| one["name"] == *name);
    let (before, after) = (list(base), list(mine));
    let mut all = list(&entry);
    all.retain(|one| {
        named(&before, &one["name"]).is_none() || named(&after, &one["name"]).is_some()
    });
    for one in &after {
        if before.contains(one) {
            continue;
        }
        let claim = one["valueRedacted"] == true && one["value"] == "";
        match named(&all, &one["name"]) {
            Some(at) => all[at] = one.clone(),
            None if claim => {}
            None => all.push(one.clone()),
        }
    }
    if all.is_empty() {
        entry.remove("environment");
    } else {
        entry.insert("environment".to_owned(), all.into());
    }
    entry
}

/// Every key of `mine` that differs from `base`, but those in `without`.
fn apply(
    entry: &mut Map<String, Value>,
    base: &Map<String, Value>,
    mine: &Map<String, Value>,
    without: &[&str],
) {
    let keys: BTreeSet<&String> = base.keys().chain(mine.keys()).collect();
    for key in keys {
        if without.contains(&key.as_str()) || base.get(key) == mine.get(key) {
            continue;
        }
        match mine.get(key) {
            Some(value) => entry.insert(key.clone(), value.clone()),
            None => entry.remove(key),
        };
    }
}

/// What is asked before an instance is removed (`confirmProviderInstanceRemoval`): the question,
/// and what it takes with it.
#[must_use]
pub fn removal_question(entry: &Map<String, Value>, reset: bool) -> (String, String) {
    let name = instance_name(entry);
    // The web app names only the settings; what else goes cannot be brought back either.
    let mut said = "Its saved settings, including any custom binary path, will be removed. \
                    Its keys and variables are deleted."
        .to_owned();
    if !reset {
        said.push_str(" Threads that use it need another provider.");
        return (format!("Remove the {name} provider instance?"), said);
    }
    let enabled = entry.get("enabled") != Some(&Value::Bool(false));
    let kind = string(entry, "driver");
    if enabled && driver(kind).is_some_and(|one| one.off_by_default) {
        said = format!("{said} It will also be turned off.");
    }
    (format!("Reset the {name} provider to its defaults?"), said)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn object(value: Value) -> Map<String, Value> {
        value.as_object().cloned().unwrap_or_default()
    }

    fn set(entry: &mut Map<String, Value>, kind: &str, key: &str, value: &str) {
        let fields = driver(kind).unwrap().fields;
        let field = fields.iter().find(|one| one.key == key).unwrap();
        set_field(entry, field, value);
    }

    #[test]
    fn an_agent_run_as_a_local_command_has_a_program_and_arguments() {
        let driver = driver("acpRegistry").unwrap();
        let keys = |entry: &Map<String, Value>| {
            let shown = visible(driver, entry).into_iter();
            shown.map(|one| (one.key, one.label)).collect::<Vec<_>>()
        };
        let mut entry = object(json!({"config": {"agentId": "devin"}}));
        assert_eq!(
            keys(&entry),
            [
                ("source", "ACP source"),
                ("agentId", "Registry agent ID"),
                ("commandPath", "Executable override"),
                ("authMethodId", "Authentication method"),
            ]
        );
        set(&mut entry, "acpRegistry", "source", "local");
        assert_eq!(
            keys(&entry),
            [("source", "ACP source"), ("commandPath", "Executable")]
        );
        set_arguments(&mut entry, vec![" --stdio ".to_owned(), String::new()]);
        assert_eq!(arguments(&entry), [" --stdio ", ""]);
        set_arguments(&mut entry, Vec::new());
        assert_eq!(entry["config"]["commandArgs"], json!([]));
        // An emptied agent id stays, as the schema's `persist`; the registry is the default.
        set(&mut entry, "acpRegistry", "agentId", "");
        set(&mut entry, "acpRegistry", "source", "registry");
        assert_eq!(entry["config"], json!({"agentId": "", "commandArgs": []}));
    }

    #[test]
    fn a_new_instance_is_offered_an_id_that_is_free() {
        let claude = driver("claudeAgent").unwrap();
        let mut taken: BTreeSet<String> = ["claudeAgent".to_owned()].into();
        assert_eq!(offered_id(claude, "Claude", &taken), "claudeAgent_2");
        assert_eq!(
            offered_id(claude, "  My  Work! ", &taken),
            "claudeAgent_my_work"
        );
        assert_eq!(offered_id(claude, "…", &taken), "claudeAgent_2");
        taken.insert("claudeAgent_my_work".to_owned());
        assert_eq!(
            offered_id(claude, "My work", &taken),
            "claudeAgent_my_work_2"
        );
        assert_eq!(offered_id(driver("pi").unwrap(), "Pi", &taken), "pi");
        // An agent typed in without a name.
        assert_eq!(offered_id(&REGISTRY, "", &taken), "acpRegistry_custom");
    }

    #[test]
    fn an_id_says_what_is_wrong_with_it() {
        let taken: BTreeSet<String> = ["claudeAgent".to_owned()].into();
        assert_eq!(id_error("", &taken).unwrap(), "Instance ID is required.");
        assert!(
            id_error("2nd", &taken)
                .unwrap()
                .starts_with("Instance ID must start")
        );
        assert!(id_error("a b", &taken).is_some());
        assert!(id_error(&"a".repeat(65), &taken).unwrap().contains("64"));
        assert_eq!(
            id_error("claudeAgent", &taken).unwrap(),
            "An instance named 'claudeAgent' already exists."
        );
        assert_eq!(id_error("claude_work-2", &taken), None);
    }

    #[test]
    fn a_new_entry_keeps_only_what_was_set() {
        let claude = driver("claudeAgent").unwrap();
        let home = claude
            .fields
            .iter()
            .find(|one| one.key == "homePath")
            .unwrap();
        let idle = claude
            .fields
            .iter()
            .find(|one| one.key == "idleCompaction")
            .unwrap();
        let fields = [
            (home, " /tmp/work ".to_owned()),
            (idle, "default".to_owned()),
        ];
        let entry = new_entry(claude, " Work ", "#22aa66", &fields);
        assert_eq!(
            Value::Object(entry),
            json!({"driver": "claudeAgent", "enabled": true, "displayName": "Work",
                "accentColor": "#22aa66", "config": {"homePath": "/tmp/work"}})
        );
        let codex = new_entry(driver("codex").unwrap(), "", "red", &[]);
        assert_eq!(
            Value::Object(codex),
            json!({"driver": "codex", "enabled": true, "config": {"setupMode": "existing"}})
        );
    }

    #[test]
    fn a_field_that_is_emptied_leaves_the_configuration() {
        let mut entry = object(json!({"driver": "claudeAgent",
            "config": {"homePath": "/a", "autoCompactWindow": "200000"}}));
        set(&mut entry, "claudeAgent", "autoCompactWindow", "20");
        assert_eq!(config_value(&entry, "autoCompactWindow"), "200000");
        set(&mut entry, "claudeAgent", "autoCompactWindow", "1000000");
        assert_eq!(config_value(&entry, "autoCompactWindow"), "1000000");
        set(&mut entry, "claudeAgent", "autoCompactWindow", "");
        set(&mut entry, "claudeAgent", "homePath", "");
        assert_eq!(entry.get("config"), None);
        let mut gravity = object(json!({"driver": "antigravity"}));
        set(&mut gravity, "antigravity", "binaryPath", "");
        assert_eq!(gravity["config"], json!({"binaryPath": ""}));
    }

    #[test]
    fn antigravity_offers_the_fields_of_its_way_to_sign_in() {
        let gravity = driver("antigravity").unwrap();
        let keys = |entry: &Map<String, Value>| -> Vec<&str> {
            visible(gravity, entry).iter().map(|one| one.key).collect()
        };
        let mut entry = object(json!({"driver": "antigravity"}));
        assert_eq!(keys(&entry), ["authMethod", "binaryPath"]);
        set(&mut entry, "antigravity", "authMethod", "agent-platform");
        assert_eq!(
            keys(&entry),
            [
                "authMethod",
                "apiKey",
                "gcpProject",
                "gcpLocation",
                "binaryPath"
            ]
        );
        // What is left over stays, so that it can be cleared.
        set(&mut entry, "antigravity", "gcpProject", "p");
        set(&mut entry, "antigravity", "authMethod", "oauth-personal");
        assert_eq!(keys(&entry), ["authMethod", "gcpProject", "binaryPath"]);
    }

    #[test]
    fn rows_that_cannot_be_saved_hold_back_all_of_them() {
        let row = |name: &str, value: &str, sensitive: bool| Row {
            saved: None,
            name: name.to_owned(),
            value: Some(value.to_owned()),
            from: None,
            sensitive,
        };
        assert!(!blocks(&row("", "", true)));
        assert!(blocks(&row("", "x", true)));
        assert!(blocks(&row("", "", false)));
        assert!(blocks(&row("1A", "", true)));
        assert!(!blocks(&row("_A1", "x", true)));
        let mut entry = object(json!({"driver": "claudeAgent"}));
        assert!(!set_variables(
            &mut entry,
            &[],
            &[row("OK", "1", true), row("no no", "", true)]
        ));
        assert_eq!(entry.get("environment"), None);
    }

    #[test]
    fn saved_secrets_go_back_as_they_came() {
        let cursor = driver("cursor").unwrap();
        let mut entry = object(json!({"driver": "cursor", "environment": [
            {"name": "CURSOR_API_KEY", "value": "", "sensitive": true, "valueRedacted": true},
            {"name": "A", "value": "", "sensitive": true, "valueRedacted": true},
            {"name": "B", "value": "", "sensitive": true, "secret": {"provider": "op", "reference": "r"}},
            {"name": "C", "value": "plain", "sensitive": false},
        ]}));
        let shown = variables(&entry, cursor.env);
        assert_eq!(shown.len(), 3);
        assert!(shown[0].saved_secret);
        assert_eq!(shown[1].from.as_ref().unwrap().provider, "op");
        let rows: Vec<Row> = shown
            .iter()
            .map(|one| Row {
                saved: Some(one.name.clone()),
                name: one.name.clone(),
                value: None,
                from: None,
                sensitive: one.sensitive,
            })
            .collect();
        let before = entry.clone();
        assert!(set_variables(&mut entry, cursor.env, &rows));
        assert_eq!(entry, before);
    }

    #[test]
    fn what_was_typed_as_a_secret_is_not_kept() {
        let mut entry = object(json!({"driver": "opencode", "config": {"serverUrl": "u"}}));
        set(&mut entry, "opencode", "serverPassword", "hunter-invented");
        let rows = [Row {
            saved: None,
            name: "TOKEN".to_owned(),
            value: Some("sk-invented".to_owned()),
            from: None,
            sensitive: true,
        }];
        assert!(set_variables(&mut entry, &[], &rows));
        let kept = Value::Object(redacted(&entry)).to_string();
        assert!(!kept.contains("invented"), "{kept}");
        let kept = redacted(&entry);
        assert_eq!(config_value(&kept, "serverPassword"), REDACTED);
        assert!(variables(&kept, &[])[0].saved_secret);
    }

    #[test]
    fn a_held_change_is_made_on_what_the_server_has() {
        let claim = json!({"name": "KEY", "value": "", "sensitive": true, "valueRedacted": true});
        // A key was sent, and then the name was changed and a variable added.
        let base = object(json!({"driver": "claudeAgent", "environment": [claim]}));
        let mine = object(json!({"driver": "claudeAgent", "displayName": "Work",
            "config": {"homePath": "/w"},
            "environment": [claim, {"name": "A", "value": "1", "sensitive": false}]}));
        // The key was refused: it is not claimed, and the rest is made.
        let theirs = object(json!({"driver": "claudeAgent", "enabled": false}));
        assert_eq!(
            Value::from(rebase(&base, &mine, &theirs)),
            json!({"driver": "claudeAgent", "enabled": false, "displayName": "Work",
                "config": {"homePath": "/w"},
                "environment": [{"name": "A", "value": "1", "sensitive": false}]})
        );
        // It was taken: it stays as the server has it.
        let theirs = object(json!({"driver": "claudeAgent", "environment": [claim]}));
        let made = rebase(&base, &mine, &theirs);
        assert_eq!(made["environment"][0], claim);
        assert_eq!(made["environment"][1]["name"], "A");
        // Taken away while waiting.
        let none = object(json!({"driver": "claudeAgent"}));
        assert_eq!(rebase(&base, &none, &theirs), none);
    }

    #[test]
    fn a_refusal_never_repeats_a_secret() {
        let entry = object(json!({"driver": "opencode",
            "config": {"serverPassword": "pw-invented"},
            "environment": [
                {"name": "A", "value": "sk-invented", "sensitive": true},
                {"name": "B", "value": "plain", "sensitive": false}]}));
        let secrets = typed_secrets(&entry);
        assert_eq!(secrets.len(), 2);
        for words in ["bad value sk-invented here", "pw-invented"] {
            assert_eq!(
                refusal_words(words, &secrets),
                "The settings update failed."
            );
        }
        let quoted = vec![r#"a"b\c"#.to_owned()];
        assert_eq!(
            refusal_words(r#"{"value":"a\"b\\c"}"#, &quoted),
            "The settings update failed."
        );
        let inside = json!({ "value": r#"a"b\c"# }).to_string();
        let twice = json!({ "request": inside }).to_string();
        assert_eq!(
            refusal_words(&twice, &quoted),
            "The settings update failed."
        );
        assert_eq!(refusal_words("plain is taken", &secrets), "plain is taken");
    }

    #[test]
    fn a_drivers_own_variable_is_set_and_taken_away() {
        let field = driver("kiro").unwrap().env[0];
        let mut entry = object(json!({"driver": "kiro"}));
        set_env(&mut entry, &field, " k ");
        assert_eq!(
            entry["environment"],
            json!([{"name": "KIRO_API_KEY", "value": "k", "sensitive": true}])
        );
        set_env(&mut entry, &field, "");
        assert_eq!(entry.get("environment"), None);
    }

    #[test]
    fn the_question_before_removing_names_the_instance() {
        let entry = object(json!({"driver": "claudeAgent", "displayName": "Work"}));
        assert_eq!(
            removal_question(&entry, false).0,
            "Remove the Work provider instance?"
        );
        let said = removal_question(&entry, false).1;
        assert!(
            said.ends_with("Threads that use it need another provider."),
            "{said}"
        );
        assert!(said.contains("keys and variables are deleted"), "{said}");
        let off = object(json!({"driver": "pi"}));
        let (title, said) = removal_question(&off, true);
        assert_eq!(title, "Reset the Pi provider to its defaults?");
        assert!(said.ends_with("It will also be turned off."));
    }
}
