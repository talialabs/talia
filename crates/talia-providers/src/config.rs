//! Which provider instances the server settings name, as upstream's
//! `ProviderInstanceRegistryHydration` derives them.

use serde_json::Value;
use talia_contracts::{
    ProviderDriverKind, ProviderInstanceConfig, ProviderInstanceId, ServerSettings,
};

pub const CLAUDE: &str = "claudeAgent";

/// The drivers that get an instance of their own name when the settings have
/// none.
const BUILT_IN: [&str; 9] = [
    "codex",
    CLAUDE,
    "cursor",
    "fx",
    "opencode",
    "antigravity",
    "kiro",
    "pi",
    "muse",
];

/// The settings as they are when nothing was ever saved.
pub fn default_settings() -> ServerSettings {
    serde_json::from_value(Value::Object(serde_json::Map::new()))
        .expect("every server setting has a default")
}

#[derive(Clone, Debug, PartialEq)]
pub struct Instance {
    pub id: ProviderInstanceId,
    pub entry: ProviderInstanceConfig,
}

impl Instance {
    pub fn driver(&self) -> &str {
        self.entry.driver.as_str()
    }

    pub fn display_name(&self) -> Option<&str> {
        let name = self.entry.display_name.as_ref()?.as_ref()?;
        Some(name.as_str())
    }

    pub fn accent_color(&self) -> Option<&str> {
        let color = self.entry.accent_color.as_ref()?.as_ref()?;
        Some(color.as_str())
    }

    /// A key of the driver's own part of the entry.
    pub fn config(&self, key: &str) -> Option<&Value> {
        self.entry.config.as_ref()?.get(key)
    }

    /// Whether the two entries run the same agent the same way: at most the
    /// name, the colour and the usage access differ (`runtimeEqual`).
    pub fn runs_as(&self, other: &Instance) -> bool {
        self.id == other.id && same_runtime(&self.entry, &other.entry)
    }

    /// `resolveProviderInstanceEnabled`: either switch turns an instance off.
    pub fn enabled(&self) -> bool {
        let in_config = self.config("enabled").and_then(Value::as_bool);
        if self.driver() == "grok" || self.entry.enabled == Some(false) || in_config == Some(false)
        {
            return false;
        }
        let by_default = !matches!(
            self.driver(),
            "cursor" | "fx" | "kiro" | "muse" | "pi" | "opencode" | "antigravity"
        );
        self.entry.enabled.or(in_config).unwrap_or(by_default)
    }
}

/// Every instance: those in the settings, the built-in ones they do not name,
/// and those a project turns on even though they are off for the machine.
pub fn instances(settings: &ServerSettings) -> Vec<Instance> {
    let mut instances: Vec<Instance> = settings
        .provider_instances
        .iter()
        .map(|(id, entry)| Instance {
            id: id.clone(),
            entry: entry.clone(),
        })
        .collect();
    for driver in BUILT_IN {
        if instances
            .iter()
            .any(|instance| instance.id.as_str() == driver)
        {
            continue;
        }
        let (Ok(id), Ok(driver)) = (
            ProviderInstanceId::new(driver),
            ProviderDriverKind::new(driver),
        ) else {
            continue;
        };
        instances.push(Instance {
            id,
            entry: bare_entry(driver),
        });
    }
    for overrides in settings.project_settings_overrides.values() {
        let Some(switched) = &overrides.provider_instances else {
            continue;
        };
        for (id, switch) in switched {
            if switch.enabled != Some(true) {
                continue;
            }
            let Some(instance) = instances.iter_mut().find(|instance| &instance.id == id) else {
                continue;
            };
            if instance.enabled() {
                continue;
            }
            instance.entry.enabled = Some(true);
            if let Some(config) = instance.entry.config.as_mut()
                && config.get("enabled") == Some(&Value::Bool(false))
            {
                config["enabled"] = Value::Bool(true);
            }
        }
    }
    instances
}

pub(crate) fn same_runtime(a: &ProviderInstanceConfig, b: &ProviderInstanceConfig) -> bool {
    let runtime = |entry: &ProviderInstanceConfig| ProviderInstanceConfig {
        display_name: None,
        accent_color: None,
        usage_access: None,
        ..entry.clone()
    };
    runtime(a) == runtime(b)
}

fn bare_entry(driver: ProviderDriverKind) -> ProviderInstanceConfig {
    ProviderInstanceConfig {
        driver,
        display_name: None,
        accent_color: None,
        environment: None,
        enabled: None,
        usage_access: None,
        config: None,
    }
}
