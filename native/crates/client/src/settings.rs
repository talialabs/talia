//! Settings, limits, accounts and the servers this app knows: the requests, and what their answers
//! mean. Here are the server's settings and its providers, as the web app's settings read and change
//! them: the configuration of `subscribeServerConfig`, and the payloads of `server.updateSettings`.

use std::io;

use serde_json::{Map, Value, json};

use crate::catalog::{self, Catalog};
use crate::own_words;
use crate::store::Store;
use crate::wire::{ModelSelection, OptionValue};

/// Light, dark, or as the system is. Kept on this device, as the web app keeps it in the browser.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Appearance {
    #[default]
    System,
    Light,
    Dark,
}

impl Appearance {
    /// Dark or light; none follows the system.
    #[must_use]
    pub fn dark(self) -> Option<bool> {
        match self {
            Self::System => None,
            Self::Light => Some(false),
            Self::Dark => Some(true),
        }
    }

    #[must_use]
    pub fn of(dark: Option<bool>) -> Self {
        match dark {
            None => Self::System,
            Some(false) => Self::Light,
            Some(true) => Self::Dark,
        }
    }
}

const APPEARANCE: &str = "appearance";
const WORD_WRAP: &str = "word-wrap";

impl Store {
    /// What was last chosen on this device.
    #[must_use]
    pub fn appearance(&self) -> Appearance {
        let kept = std::fs::read_to_string(self.folder().join(APPEARANCE));
        match kept.as_deref().map(str::trim) {
            Ok("light") => Appearance::Light,
            Ok("dark") => Appearance::Dark,
            _ => Appearance::System,
        }
    }

    /// # Errors
    /// When the file cannot be written.
    pub fn keep_appearance(&self, appearance: Appearance) -> io::Result<()> {
        let _lock = self.hold_choices()?;
        let word = match appearance {
            Appearance::System => "system",
            Appearance::Light => "light",
            Appearance::Dark => "dark",
        };
        self.put_file(APPEARANCE, word.as_bytes())
    }
}

impl Store {
    /// Whether long lines of code and diffs wrap, unless a block's own switch says otherwise:
    /// the web app's "Word wrap", which it also keeps on its device. It starts on.
    #[must_use]
    pub fn word_wrap(&self) -> bool {
        let kept = std::fs::read_to_string(self.folder().join(WORD_WRAP));
        !kept.is_ok_and(|word| word.trim() == "off")
    }

    /// # Errors
    /// When the file cannot be written.
    pub fn keep_word_wrap(&self, on: bool) -> io::Result<()> {
        let _lock = self.hold_choices()?;
        self.put_choice(WORD_WRAP, if on { b"on" } else { b"off" })
    }
}

/// The call that brings the configuration and its changes, and what it asks for.
pub const SUBSCRIBE: &str = "subscribeServerConfig";
/// The call that changes a setting. It answers with all settings.
pub const UPDATE: &str = "server.updateSettings";

/// What the app asks for with [`SUBSCRIBE`].
///
/// Without what each provider offers in each folder it looked into: that is megabytes, and comes
/// again with every change of a usage limit. [`crate::places::scan`] asks for the one folder that
/// is needed.
#[must_use]
pub fn subscribe() -> Value {
    json!({
        "usageLimitSources": true,
        "hostPressure": true,
        "workspaceSnapshotsOnDemand": true,
    })
}

/// The kind of machine a server runs on, which clients draw an icon for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Machine {
    #[default]
    Server,
    Cloud,
    Linux,
    Desktop,
    Laptop,
    MacMini,
    MacStudio,
}

impl Machine {
    pub const ALL: [Self; 7] = [
        Self::Server,
        Self::Cloud,
        Self::Linux,
        Self::Desktop,
        Self::Laptop,
        Self::MacMini,
        Self::MacStudio,
    ];

    /// The word of the wire.
    #[must_use]
    pub const fn wire(self) -> &'static str {
        match self {
            Self::Server => "server",
            Self::Cloud => "cloud",
            Self::Linux => "linux",
            Self::Desktop => "desktop",
            Self::Laptop => "laptop",
            Self::MacMini => "mac-mini",
            Self::MacStudio => "mac-studio",
        }
    }

    fn read(value: &Value) -> Option<Self> {
        Self::ALL.into_iter().find(|one| value == one.wire())
    }
}

/// The parts of it in which the server says what is wrong.
const WORDED: [&str; 2] = ["providers", "usageLimitSources"];

/// The server's configuration as last heard.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Config {
    value: Value,
}

impl Config {
    /// Takes one item of the stream. True when it changed something.
    pub fn apply(&mut self, event: &Value) -> bool {
        let (part, new) = match event["type"].as_str() {
            Some("snapshot") => {
                let mut new = event["config"].clone();
                for part in WORDED {
                    if let Some(part) = new.get_mut(part) {
                        own_words::rename_in(part);
                    }
                }
                let changed = self.value != new;
                self.value = new;
                return changed;
            }
            Some("providerStatuses") => ("providers", &event["payload"]["providers"]),
            // Its problems with the file come along.
            Some("keybindingsUpdated") => {
                let payload = &event["payload"];
                let keys = self.set("keybindings", payload["keybindings"].clone());
                return self.set("issues", payload["issues"].clone()) || keys;
            }
            Some("settingsUpdated") => ("settings", &event["payload"]["settings"]),
            Some("usageLimitSourcesUpdated") => ("usageLimitSources", &event["payload"]["sources"]),
            Some("hostPressureUpdated") => ("hostPressure", &event["payload"]),
            _ => return false,
        };
        let new = match WORDED.contains(&part) {
            true => own_words::renamed(new),
            false => new.clone(),
        };
        self.set(part, new)
    }

    /// The settings of the answer of [`UPDATE`].
    pub fn saved(&mut self, settings: Value) -> bool {
        self.set("settings", settings)
    }

    fn set(&mut self, part: &str, new: Value) -> bool {
        let Some(config) = self.value.as_object_mut() else {
            return false;
        };
        if new.is_null() || config.get(part) == Some(&new) {
            return false;
        }
        config.insert(part.to_owned(), new);
        true
    }

    #[must_use]
    pub fn loaded(&self) -> bool {
        self.value.is_object()
    }

    #[must_use]
    pub fn value(&self) -> &Value {
        &self.value
    }

    #[must_use]
    pub fn settings(&self) -> &Value {
        &self.value["settings"]
    }

    /// What the server cannot read of its keybindings file, when it cannot
    /// (`createKeybindingsUpdateToastController`).
    #[must_use]
    pub fn keybindings_problem(&self) -> Option<&str> {
        let issues = self.value["issues"].as_array()?;
        let of_keys = |issue: &&Value| {
            let kind = issue["kind"].as_str();
            kind.is_some_and(|kind| kind.starts_with("keybindings."))
        };
        issues.iter().find(of_keys)?["message"].as_str()
    }

    /// What the user chose for this machine, else what the server found, else a server
    /// (`resolveEnvironmentMachineKind`).
    #[must_use]
    pub fn machine(&self) -> Machine {
        Machine::read(&self.value["settings"]["environmentIcon"])
            .or_else(|| Machine::read(&self.value["environment"]["platform"]["machine"]))
            .unwrap_or_default()
    }

    #[must_use]
    pub fn catalog(&self) -> Catalog {
        Catalog::read(&self.value)
    }

    /// The configuration as it holds for `project`, of which `held` are the server's settings with
    /// what is on its way.
    #[must_use]
    pub fn in_project(&self, held: &Value, project: &str) -> Self {
        Self {
            value: crate::project_accounts::config(&self.value, held, project),
        }
    }

    /// The same configuration with other settings.
    #[must_use]
    pub fn with_settings(&self, settings: Value) -> Self {
        let mut other = self.clone();
        if let Some(value) = other.value.as_object_mut() {
            value.insert("settings".to_owned(), settings);
        }
        other
    }
}

fn text(value: &Value, key: &str) -> String {
    value[key].as_str().unwrap_or_default().to_owned()
}

fn list<'a>(value: &'a Value, key: &str) -> &'a [Value] {
    value[key].as_array().map_or(&[], Vec::as_slice)
}

/// A model and its options as the settings keep them.
#[must_use]
pub fn selection(value: &Value) -> Option<ModelSelection> {
    Some(ModelSelection {
        instance_id: value["instanceId"].as_str()?.to_owned(),
        model: value["model"].as_str()?.to_owned(),
        options: list(value, "options")
            .iter()
            .filter_map(|option| {
                Some(OptionValue {
                    id: option["id"].as_str()?.to_owned(),
                    value: option["value"].clone(),
                })
            })
            .collect(),
    })
}

/// What a new thread starts with.
#[derive(Clone, Debug, PartialEq)]
pub struct Defaults {
    /// The model the user chose, or none when it is chosen automatically.
    pub model: Option<ModelSelection>,
    /// The model a new thread gets now.
    pub effective: Option<ModelSelection>,
    pub fallback: Option<ModelSelection>,
    /// The access mode.
    pub access: String,
    /// `local` or `worktree`; none lets the project or `t3.json` say.
    pub workspace: Option<String>,
    /// A new worktree starts from the remote's branch (`newWorktreesStartFromOrigin`).
    pub from_origin: bool,
}

/// The access mode of a server that was never told one.
pub const DEFAULT_ACCESS: &str = "full-access";

/// What the server picks by itself: the default model of the first healthy provider of the first
/// kind, else of the first that is on (`resolveProjectDefaultProviderModelSelection`).
fn automatic(config: &Value) -> Option<ModelSelection> {
    let on = |one: &&Value| one["enabled"] == json!(true) && one["availability"] != "unavailable";
    let providers = list(config, "providers");
    let healthy = |one: &&Value| on(one) && one["status"] == "ready";
    let first = providers.first().map(|one| one["driver"].clone());
    let of_first = |one: &&Value| Some(&one["driver"]) == first.as_ref();
    let pick = |among: &dyn Fn(&&Value) -> bool| {
        providers
            .iter()
            .filter(|one| among(one))
            .find(healthy)
            .or_else(|| {
                providers
                    .iter()
                    .filter(|one| among(one))
                    .find(|one| on(one) && one["status"] != "error")
            })
    };
    let provider = pick(&of_first).or_else(|| pick(&|_| true))?;
    let models = list(provider, "models");
    let custom = |model: &&Value| model["isCustom"] == json!(true);
    let model = models
        .iter()
        .find(|model| model["isDefault"] == json!(true) && !custom(model))
        .or_else(|| models.iter().find(|model| !custom(model)))
        .or_else(|| models.first())?;
    Some(ModelSelection {
        instance_id: text(provider, "instanceId"),
        model: text(model, "slug"),
        options: Vec::new(),
    })
}

#[must_use]
pub fn defaults(config: &Config) -> Defaults {
    let settings = config.settings();
    let model = selection(&settings["defaultModelSelection"]);
    Defaults {
        effective: model.clone().or_else(|| automatic(config.value())),
        model,
        fallback: selection(&settings["fallbackModelSelection"]),
        access: settings["defaultRuntimeMode"]
            .as_str()
            .unwrap_or(DEFAULT_ACCESS)
            .to_owned(),
        workspace: settings["defaultThreadEnvMode"].as_str().map(str::to_owned),
        // On unless it was switched off.
        from_origin: settings["newWorktreesStartFromOrigin"] != json!(false),
    }
}

/// The payload that changes `key` of the settings; `null` resets it.
#[must_use]
pub fn patch(key: &str, value: Value) -> Value {
    let mut patch = Map::new();
    patch.insert(key.to_owned(), value);
    json!({ "patch": patch })
}

/// The payload that sets the default or the fallback model.
#[must_use]
pub fn patch_model(key: &str, model: Option<&ModelSelection>) -> Value {
    patch(key, model.map_or(Value::Null, catalog::selection))
}

/// A provider as the settings list it.
#[derive(Clone, Debug, PartialEq)]
pub struct Provider {
    pub instance: String,
    pub driver: String,
    pub name: String,
    pub enabled: bool,
    pub tone: Tone,
    /// `Authenticated · Max`, `Not found`, …
    pub headline: String,
    /// What the server says about it.
    pub detail: Option<String>,
    pub email: Option<String>,
    pub version: Option<String>,
    pub signed_out: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Plain,
    Warning,
    Error,
}

/// The web app's order of the drivers (`PROVIDER_SETTINGS`); others follow as they came.
const ORDER: [&str; 2] = ["codex", "claudeAgent"];

/// The providers of the settings page.
#[must_use]
pub fn providers(config: &Config) -> Vec<Provider> {
    let mut rows: Vec<Provider> = list(config.value(), "providers")
        .iter()
        .map(provider)
        .collect();
    rows.sort_by_key(|one| {
        ORDER
            .iter()
            .position(|driver| *driver == one.driver)
            .unwrap_or(ORDER.len())
    });
    rows
}

/// As the web app's `getProviderSummary`.
fn provider(value: &Value) -> Provider {
    let driver = text(value, "driver");
    let auth = &value["auth"];
    let enabled = value["enabled"] == json!(true);
    let message = value["message"].as_str().map(str::to_owned);
    let status = value["status"].as_str().unwrap_or("warning");
    let label = if auth["type"] == "customEndpoint" {
        Some("Custom API endpoint".to_owned())
    } else {
        auth["label"]
            .as_str()
            .or_else(|| auth["type"].as_str())
            .map(str::to_owned)
    };
    // Its own check sees that it is installed, not that Google knows the account
    // (`isAntigravitySignInUnchecked`).
    let unchecked = driver == "antigravity"
        && status == "warning"
        && auth["status"] == "unknown"
        && matches!(
            auth["type"].as_str(),
            None | Some("oauth-personal" | "oauth-business")
        );
    let (headline, detail, tone) = if !enabled || status == "disabled" {
        let detail = message.clone().unwrap_or_else(|| {
            "This provider is installed but disabled for new sessions in talia.".to_owned()
        });
        ("Disabled", Some(detail), Tone::Plain)
    } else if value["installed"] != json!(true) {
        let detail = message
            .clone()
            .unwrap_or_else(|| "CLI not detected on PATH.".to_owned());
        ("Not found", Some(detail), Tone::Error)
    } else if auth["status"] == "unauthenticated" {
        let tone = if status == "error" {
            Tone::Error
        } else {
            Tone::Warning
        };
        ("Not authenticated", message.clone(), tone)
    } else if unchecked {
        let words = "Installed · Sign-in not checked";
        (words, message.clone(), Tone::Plain)
    } else if status == "warning" {
        let detail = message.clone().unwrap_or_else(|| {
            "The provider is installed, but the server could not fully verify it.".to_owned()
        });
        ("Needs attention", Some(detail), Tone::Warning)
    } else if status == "error" {
        let detail = message
            .clone()
            .unwrap_or_else(|| "The provider failed its startup checks.".to_owned());
        ("Unavailable", Some(detail), Tone::Error)
    } else if auth["status"] == "authenticated" {
        ("Authenticated", message.clone(), Tone::Plain)
    } else {
        ("Available", message.clone(), Tone::Plain)
    };
    let headline = match label {
        Some(way) if matches!(headline, "Authenticated" | "Not authenticated") => {
            format!("{headline} · {way}")
        }
        _ => headline.to_owned(),
    };
    let instance = text(value, "instanceId");
    let name = crate::usage::login_name(&instance, &driver, &text(value, "displayName"));
    Provider {
        instance,
        name,
        enabled,
        tone,
        headline,
        detail,
        email: auth["email"].as_str().map(str::to_owned),
        version: value["version"].as_str().map(crate::updates::version_label),
        signed_out: auth["status"] == "unauthenticated",
        driver,
    }
}

/// The model that writes titles and the like when none was chosen (the schema's default).
#[must_use]
pub fn text_generation_default() -> Value {
    json!({"instanceId": "codex", "model": "gpt-6-luna",
        "options": [{"id": "reasoningEffort", "value": "low"}]})
}

/// The payload that switches a provider on or off: its whole entry, changed. When the provider
/// that writes titles and the like goes off, that choice goes back to its default.
#[must_use]
pub fn enable(config: &Config, instance: &str, driver: &str, on: bool) -> Value {
    let settings = config.settings();
    let mut entry = match &settings["providerInstances"][instance] {
        Value::Object(entry) => entry.clone(),
        _ => Map::from_iter([("driver".to_owned(), driver.into())]),
    };
    entry.insert("enabled".to_owned(), on.into());
    let mut patch = Map::new();
    if !on && settings["textGenerationModelSelection"]["instanceId"] == instance {
        patch.insert(
            "textGenerationModelSelection".to_owned(),
            text_generation_default(),
        );
    }
    json!({
        "patch": patch,
        "providerInstanceMutation": {"operation": "upsert", "instanceId": instance, "instance": entry},
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config() -> Config {
        let mut config = Config::default();
        config.apply(&json!({"version": 1, "type": "snapshot", "config": {
            "providers": [
                {"instanceId": "claudeAgent", "driver": "claudeAgent", "enabled": true,
                 "installed": true, "status": "ready", "version": "2.1.0",
                 "auth": {"status": "authenticated", "label": "Max", "email": "a@example.com"},
                 "models": [{"slug": "haiku", "name": "H"},
                            {"slug": "opus", "name": "O", "isDefault": true}]},
                {"instanceId": "codex", "driver": "codex", "enabled": true, "installed": false,
                 "status": "error", "auth": {"status": "unknown"}, "models": []}
            ],
            "settings": {"textGenerationModelSelection": {"instanceId": "codex", "model": "m"},
                "defaultRuntimeMode": "auto"}
        }}));
        config
    }

    #[test]
    fn the_chosen_icon_wins_over_what_the_server_found() {
        let of = |settings: Value, platform: Value| {
            let mut config = Config::default();
            config.apply(&json!({"type": "snapshot",
                "config": {"settings": settings, "environment": {"platform": platform}}}));
            config.machine()
        };
        assert_eq!(Config::default().machine(), Machine::Server);
        assert_eq!(of(json!({}), json!({})), Machine::Server);
        assert_eq!(of(json!({}), json!({"machine": "cloud"})), Machine::Cloud);
        assert_eq!(
            of(
                json!({"environmentIcon": "mac-mini"}),
                json!({"machine": "cloud"})
            ),
            Machine::MacMini
        );
        for one in Machine::ALL {
            assert_eq!(of(json!({"environmentIcon": one.wire()}), json!({})), one);
        }
    }

    #[test]
    fn the_appearance_stays_on_this_device() {
        let home = tempfile::tempdir().unwrap();
        let store = Store::in_home(home.path());
        assert_eq!(store.appearance(), Appearance::System);
        for one in [Appearance::Dark, Appearance::Light, Appearance::System] {
            store.keep_appearance(one).unwrap();
            assert_eq!(store.appearance(), one);
            assert_eq!(Appearance::of(one.dark()), one);
        }
    }

    #[test]
    fn events_change_their_part_only() {
        let mut config = config();
        assert!(config.apply(&json!({"type": "settingsUpdated",
            "payload": {"settings": {"defaultThreadEnvMode": "worktree"}}})));
        assert_eq!(defaults(&config).workspace.as_deref(), Some("worktree"));
        assert_eq!(providers(&config).len(), 2);
        assert!(!config.apply(&json!({"type": "keybindingsUpdated", "payload": {}})));
        assert!(!config.saved(config.settings().clone()));
    }

    #[test]
    fn the_automatic_model_is_of_a_healthy_provider() {
        let defaults = defaults(&config());
        assert_eq!(defaults.model, None);
        let picked = defaults.effective.expect("a model");
        assert_eq!(
            (picked.instance_id.as_str(), picked.model.as_str()),
            ("claudeAgent", "opus")
        );
        assert_eq!(defaults.access, "auto");
        assert!(defaults.from_origin);
        let mut off = self::config();
        off.saved(json!({"newWorktreesStartFromOrigin": false}));
        assert!(!self::defaults(&off).from_origin);
    }

    #[test]
    fn providers_say_what_is_wrong() {
        let rows = providers(&config());
        assert_eq!(rows[0].driver, "codex");
        assert_eq!(rows[0].headline, "Not found");
        assert_eq!(rows[0].detail.as_deref(), Some("CLI not detected on PATH."));
        assert_eq!(rows[1].headline, "Authenticated · Max");
        assert_eq!(rows[1].detail, None);
        assert_eq!(rows[1].version.as_deref(), Some("v2.1.0"));
    }

    #[test]
    fn switching_off_sends_the_entry_and_frees_the_title_writer() {
        let payload = enable(&config(), "codex", "codex", false);
        assert_eq!(payload["providerInstanceMutation"]["operation"], "upsert");
        assert_eq!(
            payload["providerInstanceMutation"]["instance"]["enabled"],
            false
        );
        assert_eq!(
            payload["patch"]["textGenerationModelSelection"]["model"],
            "gpt-6-luna"
        );
        let payload = enable(&config(), "claudeAgent", "claudeAgent", true);
        assert_eq!(payload["patch"], json!({}));
    }
}
