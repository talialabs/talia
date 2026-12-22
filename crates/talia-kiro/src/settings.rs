//! One instance as the settings describe it (`KiroSettings`), with the
//! environment `kiro-cli` gets (`mergeProviderInstanceEnvironment`).

use std::path::Path;

use serde::Deserialize;
use serde_json::Value;
use talia_acp_registry::settings::environment;
use talia_claude::launch::expand_home;
use talia_claude::settings::Variable;
use talia_claude_cli::Env;
use talia_prims::js::trim;

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Config {
    binary_path: Option<String>,
    custom_models: Vec<Value>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Entry {
    enabled: Option<bool>,
    environment: Option<Vec<Variable>>,
    config: Option<Config>,
}

#[derive(Clone)]
pub struct Instance {
    pub enabled: bool,
    /// `binaryPath`; `kiro-cli`, which is looked up on PATH, when empty.
    pub binary: String,
    pub custom_models: Vec<Value>,
    pub env: Env,
}

impl Instance {
    /// `home` is the server's, which `~/` in the settings stands for.
    pub fn read(entry: &Value, host: &Env, home: &Path) -> Result<Self, serde_json::Error> {
        let entry = if entry.is_null() {
            Entry::default()
        } else {
            Entry::deserialize(entry)?
        };
        let config = entry.config.unwrap_or_default();
        let binary = trim(config.binary_path.as_deref().unwrap_or(""));
        Ok(Self {
            enabled: entry.enabled.unwrap_or(false),
            binary: match binary {
                "" => "kiro-cli".to_owned(),
                path => expand_home(path, home),
            },
            custom_models: config.custom_models,
            env: environment(host, entry.environment.unwrap_or_default(), home),
        })
    }
}
