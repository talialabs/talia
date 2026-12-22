//! One instance of OpenCode as the user set it up (`OpenCodeSettings`,
//! `settings.ts`).

use serde::Deserialize;
use serde_json::Value;
use talia_claude::settings::Variable;
use talia_prims::js;

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub enabled: bool,
    pub binary_path: String,
    /// Empty: talia starts `opencode serve` itself.
    pub server_url: String,
    pub server_password: String,
    pub custom_models: Vec<Value>,
    /// The user lets the account's limits be read (`usageAccess`).
    pub usage_allowed: bool,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
struct RawSettings {
    enabled: Option<bool>,
    binary_path: Option<String>,
    server_url: Option<String>,
    server_password: Option<Value>,
    custom_models: Option<Vec<Value>>,
}

#[derive(Deserialize, Default)]
struct RawInstance {
    enabled: Option<bool>,
    #[serde(default, rename = "usageAccess")]
    usage_access: Option<String>,
    #[serde(default)]
    environment: Option<Vec<Variable>>,
    #[serde(default)]
    config: Option<RawSettings>,
}

/// Reads one entry of `providerInstances`.
pub fn parse_instance(config: &Value) -> Result<(Settings, Vec<Variable>), serde_json::Error> {
    let raw = match config {
        Value::Null => RawInstance::default(),
        config => RawInstance::deserialize(config)?,
    };
    let settings = raw.config.unwrap_or_default();
    let trimmed = |text: Option<String>| js::trim(&text.unwrap_or_default()).to_owned();
    let binary = trimmed(settings.binary_path);
    let password = settings.server_password.as_ref().and_then(Value::as_str);
    let settings = Settings {
        enabled: raw.enabled.or(settings.enabled).unwrap_or(false),
        binary_path: if binary.is_empty() {
            "opencode".to_owned()
        } else {
            binary
        },
        server_url: trimmed(settings.server_url),
        server_password: password.unwrap_or_default().to_owned(),
        custom_models: settings.custom_models.unwrap_or_default(),
        usage_allowed: raw.usage_access.as_deref() == Some("allowed"),
    };
    Ok((settings, raw.environment.unwrap_or_default()))
}
