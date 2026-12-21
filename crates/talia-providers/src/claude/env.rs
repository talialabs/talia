//! The environment a Claude instance's processes get, and the homes and
//! settings files it names: upstream's `ClaudeHome.ts`, `instanceEnvironment.ts`
//! and `readClaudeSettingsEnv`.

use std::ffi::{OsStr, OsString};
use std::path::PathBuf;

use serde_json::Value;
use talia_claude::launch;
use talia_claude_cli::options::Env;
use talia_prims::js;

use super::ClaudeConfig;
use crate::config::Instance;
use crate::host::Host;

/// What a Claude Code session that started the server exports. A `claude` that
/// got these would act as part of that session.
const HOST_SESSION_VARIABLES: [&str; 12] = [
    "CLAUDECODE",
    "CLAUDE_CODE_SESSION_ID",
    "CLAUDE_CODE_HOST_SESSION_ID",
    "CLAUDE_CODE_CHILD_SESSION",
    "CLAUDE_CODE_SESSION_ATTENDED",
    "CLAUDE_CODE_MESSAGING_SOCKET",
    "CLAUDE_CODE_MESSAGING_TOKEN",
    "CLAUDE_CODE_EXECPATH",
    "CLAUDE_CODE_DESKTOP_APP_VERSION",
    "CLAUDE_EFFORT",
    "CLAUDE_PID",
    "CLAUDE_AGENT_SDK_VERSION",
];

/// Variables in which upstream expands a leading `~`.
const HOME_PATH_VARIABLES: [&str; 3] = ["CODEX_HOME", "CLAUDE_CONFIG_DIR", "GROK_HOME"];

pub fn get<'a>(env: &'a Env, name: &str) -> Option<&'a str> {
    env.get(OsStr::new(name)).and_then(|value| value.to_str())
}

fn set(env: &mut Env, name: &str, value: impl Into<OsString>) {
    env.insert(name.into(), value.into());
}

/// The environment of an instance before its Claude home is applied
/// (`mergeClaudeProcessEnvironment`).
pub fn process_env(host: &Host, instance: &Instance, config: &ClaudeConfig) -> Env {
    let mut env = host.env.clone();
    set(&mut env, "CLAUDE_CODE_ENTRYPOINT", "t3-code");
    for name in HOST_SESSION_VARIABLES
        .into_iter()
        .chain(["ELECTRON_RUN_AS_NODE"])
    {
        env.remove(OsStr::new(name));
    }
    for variable in instance.entry.environment.iter().flatten() {
        let name = variable.name.as_str();
        let value = if HOME_PATH_VARIABLES.contains(&name) {
            launch::expand_home(&variable.value, &host.home())
        } else {
            variable.value.clone()
        };
        set(&mut env, name, value);
    }
    add_install_dir(host, &mut env);
    // A Claude that is off never runs, so its settings stay unread.
    if instance.enabled()
        && let Some(entrypoint) = settings_env(host, config, &env).entrypoint
    {
        set(&mut env, "CLAUDE_CODE_ENTRYPOINT", entrypoint);
    }
    env
}

/// Where Claude's own install script puts `claude`, added to the end of `PATH`.
fn add_install_dir(host: &Host, env: &mut Env) {
    let Some(path) = env.get(OsStr::new("PATH")) else {
        return;
    };
    let home = get(env, "HOME")
        .map(js::trim)
        .filter(|home| !home.is_empty())
        .map_or_else(|| host.home(), PathBuf::from);
    let directory = format!("{}/.local/bin", home.display());
    let path = path.to_string_lossy();
    let trimmed = |entry: &str| entry.trim_end_matches(['/', '\\']).to_owned();
    if path
        .split(':')
        .any(|entry| trimmed(entry) == trimmed(&directory))
    {
        return;
    }
    let path = format!("{path}:{directory}");
    set(env, "PATH", path);
}

/// The directory Claude keeps its settings and sessions in
/// (`resolveClaudeHomePath`).
pub fn config_dir(host: &Host, config: &ClaudeConfig, env: &Env) -> PathBuf {
    if !config.home_path.is_empty() {
        return launch::resolve(None, &launch::expand_home(&config.home_path, &host.home()));
    }
    // An inherited variable was never shell-expanded, so a `~` stays literal.
    let inherited = get(env, "CLAUDE_CONFIG_DIR").map(js::trim).unwrap_or("");
    if !inherited.is_empty() {
        return launch::resolve(None, inherited);
    }
    host.home().join(".claude")
}

/// The environment the CLI itself runs with (`makeClaudeEnvironment`).
pub fn claude_env(host: &Host, config: &ClaudeConfig, env: &Env) -> Env {
    let mut env = env.clone();
    if !config.home_path.is_empty() {
        let directory = config_dir(host, config, &env);
        set(&mut env, "CLAUDE_CONFIG_DIR", directory);
    }
    env
}

#[derive(Debug, Default)]
pub struct SettingsEnv {
    pub base_url: Option<String>,
    pub entrypoint: Option<String>,
}

/// The `env` values read from Claude's user and managed settings files, the
/// later one winning.
pub fn settings_env(host: &Host, config: &ClaudeConfig, env: &Env) -> SettingsEnv {
    let mut found = SettingsEnv::default();
    for path in [
        config_dir(host, config, env).join("settings.json"),
        host.managed_dir.join("managed-settings.json"),
    ] {
        let Some(Value::Object(settings)) = std::fs::read_to_string(path)
            .ok()
            .and_then(|text| talia_json::parse_lenient(&text).ok())
        else {
            continue;
        };
        let Some(Value::Object(values)) = settings.get("env") else {
            continue;
        };
        // One of these with another type makes upstream skip the whole file.
        let text = |name: &str| match values.get(name) {
            None => Ok(None),
            Some(Value::String(value)) => Ok(Some(value.clone())),
            Some(_) => Err(()),
        };
        let (Ok(base_url), Ok(entrypoint), Ok(_)) = (
            text("ANTHROPIC_BASE_URL"),
            text("CLAUDE_CODE_ENTRYPOINT"),
            text("CLAUDE_CODE_PLUGIN_DIRS"),
        ) else {
            continue;
        };
        found.base_url = base_url.or(found.base_url);
        found.entrypoint = entrypoint
            .filter(|value| !value.is_empty())
            .or(found.entrypoint);
    }
    found
}
