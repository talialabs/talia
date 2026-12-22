//! One instance of Pi as the user set it up (`PiSettings`, `settings.ts`).

use serde::Deserialize;
use serde_json::Value;
use talia_claude::settings::Variable;
use talia_prims::js;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Settings {
    pub enabled: bool,
    pub binary_path: String,
    /// More arguments for `pi --mode rpc`, as one line.
    pub launch_args: String,
    pub custom_models: Vec<Value>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
struct RawSettings {
    enabled: Option<bool>,
    binary_path: Option<String>,
    launch_args: Option<String>,
    custom_models: Option<Vec<Value>>,
}

#[derive(Deserialize, Default)]
struct RawInstance {
    enabled: Option<bool>,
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
    let binary = js::trim(&settings.binary_path.unwrap_or_default()).to_owned();
    let settings = Settings {
        enabled: raw.enabled.or(settings.enabled).unwrap_or(false),
        binary_path: if binary.is_empty() {
            "pi".to_owned()
        } else {
            binary
        },
        launch_args: settings.launch_args.unwrap_or_default(),
        custom_models: settings.custom_models.unwrap_or_default(),
    };
    Ok((settings, raw.environment.unwrap_or_default()))
}
