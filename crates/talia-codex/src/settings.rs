//! One instance of Codex as the user set it up: which program, with which
//! arguments and environment, and where its home is (`CodexHomeLayout.ts`).

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde_json::Value;
use talia_claude::launch;
use talia_claude::settings::{Variable, agent_env, set, var};
use talia_codex_client::{Command, Env};
use talia_prims::js;

#[derive(Clone, Debug, PartialEq)]
pub struct CodexSettings {
    pub enabled: bool,
    pub binary_path: String,
    pub home_path: String,
    /// A home with another login that shares everything else with `home_path`.
    pub shadow_home_path: String,
    pub launch_args: String,
    pub custom_models: Vec<Value>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
struct RawSettings {
    enabled: Option<bool>,
    binary_path: Option<String>,
    home_path: Option<String>,
    shadow_home_path: Option<String>,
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
pub fn parse_instance(config: &Value) -> Result<(CodexSettings, Vec<Variable>), serde_json::Error> {
    let raw = match config {
        Value::Null => RawInstance::default(),
        config => RawInstance::deserialize(config)?,
    };
    let settings = raw.config.unwrap_or_default();
    let trimmed = |text: Option<String>| js::trim(&text.unwrap_or_default()).to_owned();
    let binary = trimmed(settings.binary_path);
    let settings = CodexSettings {
        enabled: raw.enabled.or(settings.enabled).unwrap_or(true),
        binary_path: if binary.is_empty() {
            "codex".to_owned()
        } else {
            binary
        },
        home_path: trimmed(settings.home_path),
        shadow_home_path: trimmed(settings.shadow_home_path),
        launch_args: settings.launch_args.unwrap_or_default(),
        custom_models: settings.custom_models.unwrap_or_default(),
    };
    Ok((settings, raw.environment.unwrap_or_default()))
}

/// What the app-server is started with.
#[derive(Clone, Debug)]
pub struct Instance {
    pub settings: CodexSettings,
    pub env: Env,
    /// The home whose threads and settings it uses.
    pub home: PathBuf,
}

impl Instance {
    pub fn new(
        mut settings: CodexSettings,
        variables: &[Variable],
        host: &Env,
        user_home: &Path,
    ) -> Self {
        let own = [("CODEX_INTERNAL_ORIGINATOR_OVERRIDE", "T3 Code")];
        let mut env = agent_env(host, &own, variables, user_home);
        let inherited = var(&env, "CODEX_HOME").map(js::trim).unwrap_or("");
        if settings.home_path.is_empty() {
            inherited.clone_into(&mut settings.home_path);
        }
        let absolute = |path: &str| launch::resolve(None, &launch::expand_home(path, user_home));
        let home = if settings.home_path.is_empty() {
            user_home.join(".codex")
        } else {
            let home = absolute(&settings.home_path);
            set(&mut env, "CODEX_HOME", home.display().to_string());
            home
        };
        settings.binary_path = launch::expand_home(&settings.binary_path, user_home);
        // A variable of the environment takes the place of the setting.
        let args = var(&env, "T3CODE_CODEX_LAUNCH_ARGS");
        if let Some(args) = args.filter(|args| !js::trim(args).is_empty()) {
            args.clone_into(&mut settings.launch_args);
        }
        Self {
            settings,
            env,
            home,
        }
    }

    /// Why this instance cannot be used yet. Without the separate home it would
    /// run with the login of `home`, which is another account's.
    pub fn refused(&self) -> Option<&'static str> {
        let apart = !self.settings.shadow_home_path.is_empty();
        apart.then_some(
            "This Codex account has a separate account folder (shadow home), which is not \
             available on this server yet. It is not used, so that nothing runs with another \
             account's login.",
        )
    }

    /// Instances with one home can go on with each other's threads.
    pub fn continuation_key(&self) -> String {
        format!("codex:home:{}", self.home.display())
    }

    /// The app-server, in the folder the session was opened for.
    pub fn app_server(&self, cwd: PathBuf, marker: String) -> Command {
        let own = launch::tokenize(&self.settings.launch_args);
        let mut args = vec!["app-server".to_owned()];
        // A strict Codex of before 0.154 refuses the key, and its version is
        // not known here.
        if !own.iter().any(|arg| arg == "--strict-config") {
            args.extend(["-c", "thread_unload_delay_secs=0"].map(str::to_owned));
        }
        args.extend(own);
        Command {
            program: self.settings.binary_path.clone(),
            args,
            env: self.env.clone(),
            cwd: Some(cwd),
            marker,
        }
    }

    /// The zone Codex writes times in: its own `TZ`, else the server's.
    pub fn zone(&self) -> talia_prims::datetime::Zone {
        use talia_prims::datetime::Zone;
        let named = self.env.get(&OsString::from("TZ")).and_then(|zone| {
            let zone = zone.to_str()?;
            Zone::named(zone.strip_prefix(':').unwrap_or(zone))
        });
        named.unwrap_or_else(Zone::system)
    }
}
