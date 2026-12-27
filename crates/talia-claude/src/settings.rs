//! The instance's settings, the environment of its processes, and what Claude's
//! own settings files say. Upstream: `ClaudeSettings`, `Drivers/ClaudeHome.ts`,
//! `instanceEnvironment.ts`, `ClaudeModeAvailability.ts` and the settings
//! readers of `ClaudeAdapter.ts:6646-6830`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde_json::{Map, Value};
use talia_claude_cli::Env;
use talia_prims::{app_image, js};

use crate::launch;

/// `ClaudeSettings`, decoded.
#[derive(Clone, Debug, PartialEq)]
pub struct ClaudeSettings {
    pub enabled: bool,
    pub binary_path: String,
    pub home_path: String,
    pub custom_models: Vec<Value>,
    pub launch_args: String,
    pub auto_compact_window: String,
    pub idle_compaction: String,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
struct RawSettings {
    enabled: Option<bool>,
    binary_path: Option<String>,
    home_path: Option<String>,
    custom_models: Option<Vec<Value>>,
    launch_args: Option<String>,
    auto_compact_window: Option<String>,
    idle_compaction: Option<String>,
}

/// One variable of the instance. A secret nobody resolved has no value: the
/// variable is taken from the environment rather than set empty.
#[derive(Clone, Deserialize)]
#[serde(from = "Written")]
pub struct Variable {
    pub name: String,
    pub value: Option<String>,
}

/// A variable as the settings file has it, one that names a secret with an
/// empty value beside the reference.
#[derive(Deserialize)]
struct Written {
    name: String,
    #[serde(default)]
    value: Option<String>,
    #[serde(default)]
    secret: Option<serde::de::IgnoredAny>,
}

impl From<Written> for Variable {
    fn from(written: Written) -> Self {
        Self {
            name: written.name,
            value: written.value.filter(|_| written.secret.is_none()),
        }
    }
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
pub fn parse_instance(
    config: &Value,
) -> Result<(ClaudeSettings, Vec<Variable>), serde_json::Error> {
    let raw = match config {
        Value::Null => RawInstance::default(),
        config => RawInstance::deserialize(config)?,
    };
    let settings = raw.config.unwrap_or_default();
    let trimmed = |text: Option<String>| js::trim(&text.unwrap_or_default()).to_owned();
    let binary = trimmed(settings.binary_path);
    let settings = ClaudeSettings {
        enabled: raw.enabled.or(settings.enabled).unwrap_or(true),
        binary_path: if binary.is_empty() {
            "claude".to_owned()
        } else {
            binary
        },
        home_path: trimmed(settings.home_path),
        custom_models: settings.custom_models.unwrap_or_default(),
        launch_args: settings.launch_args.unwrap_or_default(),
        auto_compact_window: trimmed(settings.auto_compact_window),
        idle_compaction: settings
            .idle_compaction
            .unwrap_or_else(|| "default".to_owned()),
    };
    Ok((settings, raw.environment.unwrap_or_default()))
}

pub fn var<'a>(env: &'a Env, name: &str) -> Option<&'a str> {
    env.get(std::ffi::OsStr::new(name)).and_then(|v| v.to_str())
}

pub fn set(env: &mut Env, name: &str, value: impl Into<String>) {
    env.insert(name.into(), value.into().into());
}

/// What a Claude Code session that started talia exports. A CLI started with
/// them would act as part of that session.
const HOST_SESSION: [&str; 13] = [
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
    "ELECTRON_RUN_AS_NODE",
];

/// Where this machine keeps things.
#[derive(Clone, Debug)]
pub struct Places {
    pub home: PathBuf,
    /// `/etc/claude-code`.
    pub managed: PathBuf,
}

/// The environment of an instance's processes (`mergeClaudeProcessEnvironment`
/// and `makeClaudeEnvironment`), and its Claude home.
pub struct Instance {
    pub settings: ClaudeSettings,
    pub env: Env,
    /// `resolveClaudeHomePath`: the config directory, usually `~/.claude`.
    pub config_dir: PathBuf,
    /// Whether that is another one than this server's own.
    pub custom_home: bool,
    pub places: Places,
}

/// The environment of an agent's CLI: the server's without what belongs to the
/// server's own run, then what the driver sets, then the instance's variables.
pub fn agent_env(host: &Env, own: &[(&str, &str)], variables: &[Variable], home: &Path) -> Env {
    let mut env = host.clone();
    for name in HOST_SESSION {
        env.remove(std::ffi::OsStr::new(name));
    }
    let switch = std::ffi::OsStr::new(talia_agent_scope::SWITCH);
    if env
        .get(switch)
        .is_some_and(|it| !talia_agent_scope::is_passed_on(it.as_ref()))
    {
        env.remove(switch);
    }
    for (name, value) in own {
        set(&mut env, name, *value);
    }
    // Programs the agent starts must not find an AppImage's libraries.
    app_image::strip(&mut env);
    for variable in variables {
        match &variable.value {
            None => {
                env.remove(std::ffi::OsStr::new(&variable.name));
            }
            Some(value) => {
                let value = match variable.name.as_str() {
                    "CODEX_HOME" | "CLAUDE_CONFIG_DIR" | "GROK_HOME" => {
                        launch::expand_home(value, home)
                    }
                    _ => value.clone(),
                };
                set(&mut env, &variable.name, value);
            }
        }
    }
    add_install_path(&mut env, home);
    env
}

impl Instance {
    pub fn new(
        mut settings: ClaudeSettings,
        variables: &[Variable],
        host: &Env,
        places: Places,
    ) -> Self {
        let own = [("CLAUDE_CODE_ENTRYPOINT", "t3-code")];
        let mut env = agent_env(host, &own, variables, &places.home);
        if settings.enabled
            && let Some(entrypoint) = settings_entrypoint(&settings, &env, &places)
        {
            set(&mut env, "CLAUDE_CODE_ENTRYPOINT", entrypoint);
        }

        let inherited = var(&env, "CLAUDE_CONFIG_DIR").map(js::trim).unwrap_or("");
        let config_dir = if !settings.home_path.is_empty() {
            let expanded = launch::expand_home(&settings.home_path, &places.home);
            launch::resolve(None, &expanded)
        } else if !inherited.is_empty() {
            launch::resolve(None, inherited)
        } else {
            launch::resolve(None, &places.home.join(".claude").display().to_string())
        };
        if !settings.home_path.is_empty() {
            set(
                &mut env,
                "CLAUDE_CONFIG_DIR",
                config_dir.display().to_string(),
            );
        }
        let key = std::ffi::OsStr::new("CLAUDE_CONFIG_DIR");
        let custom_home = !settings.home_path.is_empty() || env.get(key) != host.get(key);
        settings.binary_path = launch::expand_home(&settings.binary_path, &places.home);
        Self {
            settings,
            env,
            config_dir,
            custom_home,
            places,
        }
    }

    /// Instances that reach one Claude home, through a symlink or not, can
    /// resume each other's sessions (`makeClaudeContinuationGroupKey`).
    pub fn continuation_key(&self) -> String {
        let directory = &self.config_dir;
        let real = std::fs::canonicalize(directory).unwrap_or_else(|_| directory.clone());
        format!("claude:home:{}", real.display())
    }

    /// The config directory the CLI itself uses when it runs in `cwd`.
    pub fn config_dir_in(&self, cwd: Option<&str>) -> PathBuf {
        match var(&self.env, "CLAUDE_CONFIG_DIR").map(js::trim) {
            Some(dir) if !dir.is_empty() => launch::resolve(cwd, dir),
            _ => self.places.home.join(".claude"),
        }
    }

    /// The person's settings files for a folder.
    pub(crate) fn settings_files(&self, cwd: Option<&str>) -> Vec<PathBuf> {
        self.files(cwd)
    }

    /// What an administrator put on the machine or the account.
    pub(crate) fn managed_files(&self) -> Vec<PathBuf> {
        let managed = &self.places.managed;
        let more = std::fs::read_dir(managed.join("managed-settings.d"));
        let more = more.into_iter().flatten().flatten();
        let more = more.map(|entry| entry.path());
        let mut files: Vec<_> = more
            .filter(|path| path.extension().is_some_and(|end| end == "json"))
            .collect();
        files.push(managed.join("managed-settings.json"));
        files.push(self.config_dir.join("remote-settings.json"));
        files
    }

    /// Claude's settings files, the strongest first (`settingsFilesByPrecedence`).
    fn files(&self, cwd: Option<&str>) -> Vec<PathBuf> {
        let mut files = Vec::new();
        if let Some(cwd) = cwd {
            let cwd = Path::new(cwd);
            let local = local_settings_directory(cwd, &self.places.home);
            files.push(local.join(".claude/settings.local.json"));
            if local != cwd {
                files.push(cwd.join(".claude/settings.local.json"));
            }
            files.push(cwd.join(".claude/settings.json"));
        }
        files.push(self.config_dir.join("settings.json"));
        files
    }

    pub fn snapshot(&self, cwd: Option<&str>, launch: Option<&Map<String, Value>>) -> Snapshot<'_> {
        let files = self
            .files(cwd)
            .iter()
            .filter_map(|path| read_object(path))
            .collect();
        Snapshot {
            launch: launch.cloned(),
            files,
            env: &self.env,
        }
    }

    /// `resolveToolSearchOverride`.
    pub fn tool_search_override(
        &self,
        cwd: Option<&str>,
        launch: Option<&Map<String, Value>>,
    ) -> bool {
        let value = self.snapshot(cwd, launch).env("ENABLE_TOOL_SEARCH");
        value.is_some_and(|value| forces_tool_search(&value))
    }

    /// `resolveSubagentPromptCacheTtl`.
    pub fn subagent_cache_ttl(&self, cwd: Option<&str>) -> Option<String> {
        let valid = |value: &str| matches!(value, "5m" | "1h").then(|| value.to_owned());
        if let Some(ttl) = var(&self.env, "CLAUDE_CODE_SUBAGENT_PROMPT_CACHE_TTL").and_then(valid) {
            return Some(ttl);
        }
        let managed = read_object(&self.places.managed.join("managed-settings.json"));
        let files = self.snapshot(cwd, None).files;
        managed.iter().chain(&files).find_map(|settings| {
            settings
                .get("subagentPromptCacheTtl")
                .and_then(Value::as_str)
                .and_then(valid)
        })
    }

    /// Whether the user's settings turn Claude's precomputed compaction off; a
    /// copy is not compacted for them then either.
    pub fn refuses_precompute(
        &self,
        cwd: Option<&str>,
        launch: Option<&Map<String, Value>>,
    ) -> bool {
        let snapshot = self.snapshot(cwd, launch);
        let preference = launch
            .into_iter()
            .chain(&snapshot.files)
            .find_map(|settings| {
                settings
                    .get("precomputeCompactionEnabled")
                    .and_then(Value::as_bool)
            });
        preference == Some(false)
    }

    /// `resolveAutoCompactWindow`: the tokens Claude compacts at, or `""`.
    /// `api_model` is the id the turn sends.
    pub fn auto_compact_window(
        &self,
        cwd: Option<&str>,
        launch: Option<&Map<String, Value>>,
        api_model: &str,
    ) -> String {
        let off = String::new();
        let snapshot = self.snapshot(cwd, launch);
        let truthy = |name: &str| {
            snapshot.env(name).is_some_and(|value| {
                let value = js::to_lower_case(js::trim(&value));
                matches!(value.as_str(), "1" | "true" | "yes" | "on")
            })
        };
        if truthy("DISABLE_COMPACT") || truthy("DISABLE_AUTO_COMPACT") {
            return off;
        }
        let sources = || launch.into_iter().chain(&snapshot.files);
        let enabled =
            sources().find_map(|source| source.get("autoCompactEnabled").and_then(Value::as_bool));
        if enabled == Some(false) {
            return off;
        }
        if !self.settings.auto_compact_window.is_empty() {
            return self.settings.auto_compact_window.clone();
        }
        let valid = |tokens: f64| {
            (tokens.fract() == 0.0 && (100_000.0..=1_000_000.0).contains(&tokens))
                .then(|| format!("{tokens}"))
        };
        let from_env = snapshot
            .env("CLAUDE_CODE_AUTO_COMPACT_WINDOW")
            .and_then(|value| token_count(&value))
            .and_then(valid);
        if let Some(window) = from_env {
            return window;
        }
        let model = match api_model.len().checked_sub("[1m]".len()) {
            Some(at)
                if api_model.is_char_boundary(at)
                    && api_model[at..].eq_ignore_ascii_case("[1m]") =>
            {
                &api_model[..at]
            }
            _ => api_model,
        };
        let window = sources().find_map(|settings| {
            let per_model = settings
                .get("modelSettings")
                .and_then(|models| models.get(model))
                .and_then(|model| model.get("autoCompactWindow"));
            if per_model.and_then(Value::as_str) == Some("auto") {
                return Some(String::new());
            }
            per_model
                .and_then(Value::as_f64)
                .and_then(valid)
                .or_else(|| {
                    settings
                        .get("autoCompactWindow")
                        .and_then(Value::as_f64)
                        .and_then(valid)
                })
        });
        window.unwrap_or_default()
    }

    /// `resolveClaudeModelSettingsKey`: what in the settings of `cwd` decides
    /// which id a model name stands for. Equal keys resolve model ids alike.
    /// `None` when the CLI may read them from elsewhere than talia can tell:
    /// a worktree whose main checkout has local settings about models.
    pub fn model_settings_key(&self, cwd: Option<&str>) -> Option<String> {
        let mut files = Vec::new();
        if !self.custom_home {
            files.push(self.config_dir.join("settings.json"));
        }
        if let Some(cwd) = cwd {
            let cwd = Path::new(cwd);
            // The SDK reads the local file from `cwd`, the CLI from the main
            // checkout's root.
            let root = local_settings_directory(cwd, &self.places.home);
            if root != cwd {
                let local = read_object(&root.join(".claude/settings.local.json"));
                if local.is_some_and(|local| names_a_model(&local)) {
                    return None;
                }
            }
            files.push(cwd.join(".claude/settings.json"));
            files.push(cwd.join(".claude/settings.local.json"));
        }
        files.push(self.places.managed.join("managed-settings.json"));
        let mut settings = ModelSettings::default();
        for file in files.iter().filter_map(|path| read_object(path)) {
            settings.add(&file);
        }
        Some(settings.key())
    }

    /// One value of `readClaudeSettingsEnv`.
    pub fn own_settings_env(&self, cwd: Option<&str>, name: &str) -> Option<String> {
        own_env(&self.config_dir_in(cwd), &self.places, name)
    }

    /// `resolveClaudeModeAvailability`. An unreadable settings file gives
    /// `None`, which callers treat as "no bypass".
    pub fn availability(&self, cwd: Option<&str>) -> Option<Availability> {
        let remote = bypass_file(&self.config_dir.join("remote-settings.json"))?;
        let home = bypass_file(&self.config_dir.join("settings.json"))?;
        let managed = bypass_file(&self.places.managed.join("managed-settings.json"))?;
        let mut project = Vec::new();
        if let Some(cwd) = cwd {
            let cwd = Path::new(cwd);
            let local = local_settings_directory(cwd, &self.places.home);
            project.push(bypass_file(&cwd.join(".claude/settings.json"))?);
            if local != cwd {
                project.push(bypass_file(&cwd.join(".claude/settings.local.json"))?);
            }
            project.push(bypass_file(&local.join(".claude/settings.local.json"))?);
        }
        let launch = launch::settings(&self.settings.launch_args, cwd, &self.places.home).ok()?;
        let launch = bypass(&launch.unwrap_or_default())?;

        // The strongest file that says anything about a switch decides it;
        // upstream then adds the sources the SDK does not merge.
        let merged = [&home].into_iter().chain(&project).chain([&managed]).fold(
            BypassSwitches::default(),
            |low, high| BypassSwitches {
                bypass: high.bypass.or(low.bypass),
                auto: high.auto.or(low.auto),
                nested_auto: high.nested_auto.or(low.nested_auto),
            },
        );
        let mut sources = vec![&merged, &remote, &launch];
        if self.custom_home {
            sources.push(&home);
        }
        let auto_disabled = sources.iter().any(|source| source.auto_off());
        let disabled_by = if remote.auto_off() || managed.auto_off() {
            "managed-settings"
        } else if home.auto_off() || launch.auto_off() {
            "user-settings"
        } else if project.iter().any(BypassSwitches::auto_off) {
            "project-settings"
        } else {
            "settings"
        };
        Some(Availability {
            bypass_disabled: sources.iter().any(|source| source.bypass == Some(true)),
            auto_disabled,
            auto_disabled_by: auto_disabled.then(|| disabled_by.to_owned()),
        })
    }
}

/// `ClaudeBypassAvailability`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Availability {
    pub bypass_disabled: bool,
    pub auto_disabled: bool,
    pub auto_disabled_by: Option<String>,
}

/// Each switch: `Some(true)` is `"disable"`, `Some(false)` is `false`.
#[derive(Clone, Copy, Debug, Default)]
struct BypassSwitches {
    bypass: Option<bool>,
    auto: Option<bool>,
    nested_auto: Option<bool>,
}

impl BypassSwitches {
    fn auto_off(&self) -> bool {
        self.auto == Some(true) || self.nested_auto == Some(true)
    }
}

/// A missing file sets nothing; one that cannot be read or decoded is `None`.
fn bypass_file(path: &Path) -> Option<BypassSwitches> {
    match std::fs::read(path) {
        Ok(bytes) => match talia_json::parse_lenient(&String::from_utf8_lossy(&bytes)) {
            Ok(Value::Object(settings)) => bypass(&settings),
            _ => None,
        },
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            Some(BypassSwitches::default())
        }
        Err(_) => None,
    }
}

fn bypass(settings: &Map<String, Value>) -> Option<BypassSwitches> {
    let switch = |value: Option<&Value>| match value {
        None => Some(None),
        Some(Value::Bool(false)) => Some(Some(false)),
        Some(Value::String(text)) if text == "disable" => Some(Some(true)),
        Some(_) => None,
    };
    let permissions = match settings.get("permissions") {
        None => None,
        Some(Value::Object(permissions)) => Some(permissions),
        Some(_) => return None,
    };
    let nested = |key: &str| switch(permissions.and_then(|permissions| permissions.get(key)));
    Some(BypassSwitches {
        bypass: nested("disableBypassPermissionsMode")?,
        auto: switch(settings.get("disableAutoMode"))?,
        nested_auto: nested("disableAutoMode")?,
    })
}

/// `claudeSdkLaunchArgSettings`: the SDK's settings type allows only
/// `"disable"`, so `false` is dropped. The switches move to the end.
pub fn sdk_settings(settings: &Map<String, Value>) -> Map<String, Value> {
    if bypass(settings).is_none() {
        return settings.clone();
    }
    let without = |map: &Map<String, Value>, keys: &[&str]| -> Map<String, Value> {
        map.iter()
            .filter(|(key, _)| !keys.contains(&key.as_str()))
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect()
    };
    let carry = |from: &Map<String, Value>, to: &mut Map<String, Value>, key: &str| {
        if let Some(value) = from.get(key).filter(|value| value.is_string()) {
            to.insert(key.to_owned(), value.clone());
        }
    };
    let mut out = without(settings, &["disableAutoMode", "permissions"]);
    carry(settings, &mut out, "disableAutoMode");
    if let Some(Value::Object(permissions)) = settings.get("permissions") {
        let mut kept = without(
            permissions,
            &["disableBypassPermissionsMode", "disableAutoMode"],
        );
        carry(permissions, &mut kept, "disableBypassPermissionsMode");
        carry(permissions, &mut kept, "disableAutoMode");
        out.insert("permissions".into(), Value::Object(kept));
    }
    out
}

/// The settings that apply in one folder, read now.
pub struct Snapshot<'a> {
    launch: Option<Map<String, Value>>,
    files: Vec<Map<String, Value>>,
    env: &'a Env,
}

impl Snapshot<'_> {
    /// `readEnv`: launch settings, then the files, then the process environment.
    pub fn env(&self, name: &str) -> Option<String> {
        self.launch
            .iter()
            .chain(&self.files)
            .find_map(|settings| {
                settings
                    .get("env")
                    .and_then(|env| env.get(name))
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            })
            .or_else(|| var(self.env, name).map(str::to_owned))
    }
}

fn read_object(path: &Path) -> Option<Map<String, Value>> {
    let bytes = std::fs::read(path).ok()?;
    match talia_json::parse_lenient(&String::from_utf8_lossy(&bytes)) {
        Ok(Value::Object(object)) => Some(object),
        _ => None,
    }
}

/// Variables that pick the backend, its region, or the model a family alias
/// stands for.
const MODEL_ENV: [&str; 5] = [
    "ANTHROPIC_",
    "CLAUDE_CODE_USE_",
    "AWS_",
    "CLOUD_ML_",
    "VERTEX_",
];

/// What of the settings decides how a model name is read, merged as Claude
/// Code merges files: maps key by key, lists joined.
#[derive(Default)]
struct ModelSettings {
    available: Option<Vec<Value>>,
    overrides: BTreeMap<String, Value>,
    env: BTreeMap<String, Value>,
}

impl ModelSettings {
    /// Lays a stronger file over what was read.
    fn add(&mut self, settings: &Map<String, Value>) {
        if let Some(Value::Array(models)) = settings.get("availableModels") {
            let available = self.available.get_or_insert_default();
            for model in models {
                if !available.contains(model) {
                    available.push(model.clone());
                }
            }
        }
        let entries = |key: &str| settings.get(key).and_then(Value::as_object);
        for (name, value) in entries("modelOverrides").into_iter().flatten() {
            self.overrides.insert(name.clone(), value.clone());
        }
        for (name, value) in entries("env").into_iter().flatten() {
            if MODEL_ENV.iter().any(|prefix| name.starts_with(prefix)) {
                self.env.insert(name.clone(), value.clone());
            }
        }
    }

    fn key(&self) -> String {
        serde_json::json!([self.available, self.overrides, self.env]).to_string()
    }
}

/// Whether these settings have a say in what a model name stands for.
pub fn names_a_model(settings: &Map<String, Value>) -> bool {
    let mut read = ModelSettings::default();
    read.add(settings);
    read.key() != ModelSettings::default().key()
}

/// `readClaudeSettingsEnv(…).CLAUDE_CODE_ENTRYPOINT`.
fn settings_entrypoint(settings: &ClaudeSettings, env: &Env, places: &Places) -> Option<String> {
    let inherited = var(env, "CLAUDE_CONFIG_DIR").map(js::trim).unwrap_or("");
    let config_dir = if !settings.home_path.is_empty() {
        let expanded = launch::expand_home(&settings.home_path, &places.home);
        launch::resolve(None, &expanded)
    } else if !inherited.is_empty() {
        launch::resolve(None, inherited)
    } else {
        places.home.join(".claude")
    };
    own_env(&config_dir, places, "CLAUDE_CODE_ENTRYPOINT")
        .filter(|entrypoint| !entrypoint.is_empty())
}

/// `readClaudeSettingsEnv`: user settings, then the managed ones, which win.
fn own_env(config_dir: &Path, places: &Places, name: &str) -> Option<String> {
    [
        places.managed.join("managed-settings.json"),
        config_dir.join("settings.json"),
    ]
    .iter()
    .filter_map(|path| read_object(path))
    .find_map(|settings| {
        let value = settings.get("env")?.get(name)?;
        value.as_str().map(str::to_owned)
    })
}

/// `claudeLocalSettingsDirectory`: the root of the repository, seen from a
/// worktree too.
fn local_settings_directory(cwd: &Path, home: &Path) -> PathBuf {
    for directory in cwd.ancestors() {
        if directory.join(".git").exists() {
            let root = main_checkout(directory);
            return if root == home { cwd.to_owned() } else { root };
        }
    }
    cwd.to_owned()
}

fn main_checkout(checkout: &Path) -> PathBuf {
    let own = || checkout.to_owned();
    let Ok(pointer) = std::fs::read_to_string(checkout.join(".git")) else {
        return own();
    };
    let target = pointer
        .strip_prefix("gitdir: ")
        .map(|target| target.trim_end_matches(['\r', '\n']))
        .filter(|target| !target.is_empty());
    let Some(target) = target else { return own() };
    let git_dir = launch::resolve(checkout.to_str(), target);
    let Ok(common) = std::fs::read_to_string(git_dir.join("commondir")) else {
        return own();
    };
    let common = launch::resolve(git_dir.to_str(), js::trim(&common));
    match common.parent() {
        Some(parent) if common.file_name().is_some_and(|name| name == ".git") => parent.to_owned(),
        _ => own(),
    }
}

/// `withVendorCliInstallPath`: where the vendors' install scripts put a CLI.
fn add_install_path(env: &mut Env, home: &Path) {
    let Some(path) = var(env, "PATH").map(str::to_owned) else {
        return;
    };
    let home = var(env, "HOME")
        .map(js::trim)
        .filter(|home| !home.is_empty())
        .map_or_else(|| home.display().to_string(), str::to_owned);
    let install = format!("{home}/.local/bin");
    let same =
        |entry: &str| entry.trim_end_matches(['/', '\\']) == install.trim_end_matches(['/', '\\']);
    if !path.split(':').any(same) {
        set(env, "PATH", format!("{path}:{install}"));
    }
}

/// `claudeToolSearchOverride`: Claude's automatic tool search sends every MCP
/// schema while they fit, which is replaced by always searching.
fn forces_tool_search(value: &str) -> bool {
    if value == "auto" {
        return true;
    }
    let Some(percent) = value.strip_prefix("auto:") else {
        return false;
    };
    match parse_integer(js::trim(percent)) {
        None => true,
        Some(percent) => percent > 0.0 && percent < 100.0,
    }
}

/// `parseClaudeInteger`: scientific notation, grouped digits, else `parseInt`.
fn parse_integer(text: &str) -> Option<f64> {
    if text.len() <= 32
        && text.contains(['e', 'E'])
        && text
            .bytes()
            .all(|b| b.is_ascii_digit() || b"+-.eE".contains(&b))
        && let Ok(number) = text.parse::<f64>()
    {
        return (number.fract() == 0.0).then_some(number);
    }
    let (sign, digits) = match text.strip_prefix('-') {
        Some(rest) => (-1.0, rest),
        None => (1.0, text.strip_prefix('+').unwrap_or(text)),
    };
    let grouped = |separator: char| -> Option<String> {
        let mut groups = digits.split(separator);
        let first = groups.next()?;
        let rest: Vec<&str> = groups.collect();
        let numeric = |group: &str| group.bytes().all(|b| b.is_ascii_digit());
        ((1..=3).contains(&first.len())
            && numeric(first)
            && !rest.is_empty()
            && rest.iter().all(|group| group.len() == 3 && numeric(group)))
        .then(|| format!("{first}{}", rest.concat()))
    };
    let joined = ['_', ',', '\u{a0}', '\u{202f}', ' ']
        .into_iter()
        .find_map(grouped);
    let digits = joined.as_deref().unwrap_or(digits);
    let end = digits
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(digits.len());
    digits[..end].parse::<f64>().ok().map(|n| sign * n)
}

/// `parseClaudeEnvTokenCount`: `400k`, `1M` or a plain number.
fn token_count(value: &str) -> Option<f64> {
    let value = js::trim(value);
    let (digits, multiplier) = match value.chars().next_back() {
        Some('k' | 'K') => (&value[..value.len() - 1], 1_000.0),
        Some('m' | 'M') => (&value[..value.len() - 1], 1_000_000.0),
        _ => (value, 1.0),
    };
    js::trim(digits)
        .parse::<f64>()
        .ok()
        .map(|count| count * multiplier)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_secret_nobody_resolved_is_no_value() {
        let entry = serde_json::json!({"environment": [
            {"name": "NAMED", "value": "", "sensitive": true,
             "secret": {"provider": "vault", "reference": "key"}},
            {"name": "EMPTY", "value": "", "sensitive": false},
        ]});
        let (_, variables) = parse_instance(&entry).unwrap();
        assert_eq!(variables[0].value, None);
        assert_eq!(variables[1].value.as_deref(), Some(""));
    }

    /// A talia that an agent starts, for example to test it, has scopes on as
    /// any other, but not where somebody turned them off for this server.
    #[test]
    fn agents_get_the_switch_of_the_scopes_only_where_it_turns_them_off() {
        for (switch, seen) in [("1", None), ("0", Some("0")), ("", Some(""))] {
            let mut host = Env::new();
            set(&mut host, talia_agent_scope::SWITCH, switch);
            set(&mut host, "KEPT", "1");
            // Also Codex, OpenCode, Pi and Muse.
            let env = agent_env(&host, &[], &[], Path::new("/home/someone"));
            assert_eq!(var(&env, talia_agent_scope::SWITCH), seen);
            assert_eq!(var(&env, "KEPT"), Some("1"));
        }
    }
}
