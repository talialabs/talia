//! One instance of Codex as the user set it up: which program, with which
//! arguments and environment, and where its home is (`CodexHomeLayout.ts`).

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::Deserialize;
use serde_json::Value;
use talia_claude::launch;
use talia_claude::settings::{Variable, agent_env, var};
use talia_codex_client::{Command, Env};
use talia_prims::js;

use crate::home::{HomeError, Layout};

/// Whether an account with a login that the server keeps (`setupMode: "managed"`)
/// can run. While it cannot, nobody can sign in to one either: `talia-sign-ins`
/// reads this too.
pub const RUNS_MANAGED: bool = false;
/// What the person reads until it can.
pub const NOT_YET: &str = "This ChatGPT account cannot be used yet: talia cannot run Codex with \
     a login that it keeps itself. Accounts that are signed in with `codex login` work.";

#[derive(Clone, Debug, PartialEq)]
pub struct CodexSettings {
    pub enabled: bool,
    pub binary_path: String,
    pub home_path: String,
    /// A home with another login that shares everything else with `home_path`.
    pub shadow_home_path: String,
    /// The login and the program are kept by the server, not by `codex login`.
    pub managed: bool,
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
    setup_mode: Option<String>,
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
        managed: settings.setup_mode.as_deref() == Some("managed"),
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
    pub home: Layout,
    /// The home is set up, with nothing left to say about it.
    prepared: Arc<tokio::sync::Mutex<bool>>,
}

/// The environment every Codex of the server gets.
pub(crate) fn own_env(host: &Env, variables: &[Variable], user_home: &Path) -> Env {
    let own = [("CODEX_INTERNAL_ORIGINATOR_OVERRIDE", "T3 Code")];
    agent_env(host, &own, variables, user_home)
}

impl Instance {
    pub fn new(
        mut settings: CodexSettings,
        variables: &[Variable],
        host: &Env,
        user_home: &Path,
    ) -> Self {
        let mut env = own_env(host, variables, user_home);
        let inherited = var(&env, "CODEX_HOME").map(js::trim).unwrap_or("");
        if settings.home_path.is_empty() {
            inherited.clone_into(&mut settings.home_path);
        }
        let home = Layout::new(&settings.home_path, &settings.shadow_home_path, user_home);
        home.apply(&mut env);
        settings.binary_path = launch::expand_home(&settings.binary_path, user_home);
        settings.launch_args = home.launch_args(&settings.launch_args);
        // A variable of the environment takes the place of the setting.
        let args = var(&env, "T3CODE_CODEX_LAUNCH_ARGS");
        if let Some(args) = args.filter(|args| !js::trim(args).is_empty()) {
            args.clone_into(&mut settings.launch_args);
        }
        Self::of(settings, env, home)
    }

    pub(crate) fn of(settings: CodexSettings, env: Env, home: Layout) -> Self {
        Self {
            settings,
            env,
            home,
            prepared: Arc::default(),
        }
    }

    /// Why this instance cannot be used yet. It would run with whatever login
    /// `codex` has by itself, which can be another account's.
    pub fn refused(&self) -> Option<&'static str> {
        (self.settings.managed && !RUNS_MANAGED).then_some(NOT_YET)
    }

    /// Sets the home up before an app-server is started in it. Once is enough,
    /// unless it fails or finds locks that the account does not share: these
    /// are the answer, and the next call looks again.
    pub async fn prepare(&self) -> Result<Vec<PathBuf>, HomeError> {
        let mut prepared = self.prepared.lock().await;
        if *prepared {
            return Ok(Vec::new());
        }
        let (home, managed) = (self.home.clone(), self.settings.managed);
        let locks = tokio::task::spawn_blocking(move || {
            // `CODEX_HOME` is always set for these, and Codex wants it to be there.
            if managed {
                home.make()?;
            }
            home.prepare()
        });
        let locks = locks.await;
        let locks = locks.unwrap_or_else(|panic| std::panic::resume_unwind(panic.into_panic()))?;
        *prepared = locks.is_empty();
        Ok(locks)
    }

    /// Instances with one shared home can go on with each other's threads.
    pub fn continuation_key(&self) -> String {
        format!("codex:home:{}", self.home.shared.display())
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
