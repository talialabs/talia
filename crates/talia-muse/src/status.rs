//! What the provider list says about an instance (`status.ts`): whether `muse`
//! runs, its version and the models it offers. The protocol has no word for
//! being signed in, and serves cached models while signed out, so that shows on
//! the first turn.

use std::io;
use std::process::Stdio;
use std::sync::{Arc, PoisonError};
use std::time::Duration;

use crate::host::Env;
use async_trait::async_trait;
use serde_json::{Value, json};
use talia_acp_registry::snapshot::with_custom;
use talia_kernel::ProviderStatus;
use talia_prims::datetime::DateTimeUtc;
use talia_prims::timeout;
use talia_provider::ProviderAdapter as _;

use crate::adapter::{Instance, MuseAdapter};
use crate::catalog;
use crate::msp::{Command, Connection, MspError};
use crate::serve::Serve;

/// `DEFAULT_TIMEOUT_MS`, of `muse --version`.
const VERSION_TIMEOUT: Duration = Duration::from_secs(4);
const STARTUP_TIMEOUT: Duration = Duration::from_secs(8);
/// The catalog has this long on top of the start.
const CATALOG_TIMEOUT: Duration = Duration::from_secs(4);

const NOT_INSTALLED: &str = "Muse Code CLI (`muse`) was not found. Install Muse Code and run `muse login` on this T3 server host.";
const NOT_RUN: &str =
    "Failed to execute Muse Code CLI. Check its binary path on this T3 server host.";
const VERSION_TIMED_OUT: &str = "Muse Code CLI version check timed out.";
const HALF_INSTALLED: &str = "Muse Code has not finished installing. Run `muse --version` on this T3 server host, then refresh its status.";
const FAILED: &str = "Muse Code CLI is installed but failed to run.";
const NO_CATALOG: &str = "Muse Code SDK could not read the model catalog. Check your Muse installation and run `muse login` on this T3 server host.";
const NO_MODELS: &str =
    "Muse Code returned no models. Run `muse login` on this T3 server host and refresh its status.";

/// `resolveProviderProbeTimeoutMs`: an override only makes a deadline longer.
fn probe_timeout(env: &Env, default: Duration) -> Duration {
    env.get(std::ffi::OsStr::new("T3CODE_MUSE_PROBE_TIMEOUT_MS"))
        .and_then(|it| it.to_str())
        .and_then(|it| talia_prims::js::trim(it).parse::<u64>().ok())
        .map(Duration::from_millis)
        .filter(|it| *it > default && it.as_millis() <= 2_147_483_647)
        .unwrap_or(default)
}

/// `parseMuseVersion`: `1.4.4-R2`, or any `x.y.z`.
pub fn parse_version(output: &str) -> Option<String> {
    static MUSE: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"(?-u:\b)[0-9]+\.[0-9]+\.[0-9]+-R[0-9]+(?:\.[0-9]+)?(?-u:\b)")
            .expect("the pattern is a constant")
    });
    static GENERIC: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"(?-u:\b)v?([0-9]+\.[0-9]+\.[0-9]+)(?-u:\b)")
            .expect("the pattern is a constant")
    });
    MUSE.find(output)
        .map(|found| found.as_str().to_owned())
        .or_else(|| GENERIC.captures(output).map(|found| found[1].to_owned()))
}

struct Found {
    installed: bool,
    version: Option<String>,
    status: &'static str,
    message: Option<&'static str>,
    models: Vec<Value>,
}

impl Found {
    fn without_models(
        installed: bool,
        version: Option<String>,
        status: &'static str,
        message: &'static str,
    ) -> Self {
        Self {
            installed,
            version,
            status,
            message: Some(message),
            models: Vec::new(),
        }
    }
}

impl Instance {
    fn probe_env(&self) -> Env {
        let mut env = self.env.clone();
        env.insert("MISE_OFFLINE".into(), "1".into());
        env
    }

    /// `muse --version`: its exit code and what it printed.
    async fn run_version(&self, env: &Env) -> io::Result<(Option<i32>, String, String)> {
        let mut command = tokio::process::Command::new(&self.settings.binary_path);
        command
            .arg("--version")
            .env_clear()
            .envs(env)
            .current_dir(&self.host.cwd)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .process_group(0)
            .kill_on_drop(true);
        let output = command.output().await?;
        Ok((
            output.status.code(),
            String::from_utf8_lossy(&output.stdout).into_owned(),
            String::from_utf8_lossy(&output.stderr).into_owned(),
        ))
    }

    /// A `muse serve` that may only read, asked for its models and stopped
    /// (`discoverMuseModels`).
    async fn catalog(&self, env: &Env, startup: Duration) -> Result<Vec<Value>, MspError> {
        let how = Serve {
            read_only: true,
            ..Serve::default()
        };
        let args = how.args();
        let command = Command {
            program: &self.settings.binary_path,
            args: &args,
            env,
            cwd: Some(&self.host.cwd),
        };
        let clock = &self.host.env.clock;
        let connection = Connection::spawn(
            &command,
            Arc::clone(clock),
            Arc::clone(&self.host.env.uuids),
            |_| {},
        )?;
        let listed = async {
            connection
                .initialize(how.initialize_params(), startup)
                .await?;
            let result = connection
                .request_within("model/list", json!({}), CATALOG_TIMEOUT)
                .await?;
            catalog::models(&result).map_err(MspError::Failed)
        }
        .await;
        connection.close().await;
        listed
    }

    async fn find(&self) -> Found {
        let env = self.probe_env();
        let limit = probe_timeout(&env, VERSION_TIMEOUT);
        let ran = timeout(&*self.host.env.clock, limit, self.run_version(&env)).await;
        let (code, stdout, stderr) = match ran {
            None => {
                return Found::without_models(true, None, "error", VERSION_TIMED_OUT);
            }
            Some(Err(error)) if error.kind() == io::ErrorKind::NotFound => {
                return Found::without_models(false, None, "error", NOT_INSTALLED);
            }
            Some(Err(_)) => return Found::without_models(true, None, "error", NOT_RUN),
            Some(Ok(output)) => output,
        };
        let version = parse_version(&format!("{stdout}\n{stderr}"));
        if code != Some(0) {
            let message = if stderr.contains("installed binary is missing") {
                HALF_INSTALLED
            } else {
                FAILED
            };
            return Found::without_models(true, version, "error", message);
        }
        let startup = probe_timeout(&env, STARTUP_TIMEOUT);
        let listed = timeout(
            &*self.host.env.clock,
            startup + CATALOG_TIMEOUT,
            self.catalog(&env, startup),
        )
        .await;
        match listed {
            Some(Ok(models)) => Found {
                installed: true,
                version,
                status: if models.is_empty() {
                    "warning"
                } else {
                    "ready"
                },
                message: models.is_empty().then_some(NO_MODELS),
                models,
            },
            _ => Found::without_models(true, version, "error", NO_CATALOG),
        }
    }
}

pub(crate) struct Status(pub Arc<Instance>);

impl Status {
    fn snapshot(&self, found: Found, commands: bool) -> Value {
        let settings = &self.0.settings;
        let adapter = MuseAdapter(Arc::clone(&self.0));
        let commands = if commands {
            json!([{
                "name": "compact",
                "description": "Summarize the conversation and reduce context usage",
            }])
        } else {
            json!([])
        };
        let mut out = json!({
            "displayName": "Muse Code",
            "continuation": { "groupKey": adapter.continuation_key() },
            "showInteractionModeToggle": false,
            "reportsContextWindow": true,
            "supportedRuntimeModes": ["approval-required", "auto", "full-access"],
            "setup": { "canAuthenticate": false, "canInstall": false },
            "enabled": settings.enabled,
            "installed": found.installed,
            "version": found.version,
            "status": if settings.enabled { found.status } else { "disabled" },
            "auth": { "status": "unknown" },
            "models": with_custom(found.models, &settings.custom_models, &catalog::fallback_capabilities()),
            "slashCommands": commands,
            "skills": [],
        });
        if let Some(message) = found.message {
            out["message"] = message.into();
        }
        out
    }
}

#[async_trait]
impl ProviderStatus for Status {
    fn pending(&self, _now: i64) -> Value {
        let enabled = self.0.settings.enabled;
        let message = if enabled {
            "Checking Muse Code CLI availability..."
        } else {
            "Muse Code is disabled in T3 Code settings."
        };
        self.snapshot(
            Found::without_models(false, None, "warning", message),
            enabled,
        )
    }

    async fn check(&self, now: i64) -> Value {
        if !self.0.settings.enabled {
            return self.pending(now);
        }
        let found = self.0.find().await;
        let version = found.version.clone();
        let snapshot = self.snapshot(found, true);
        *self
            .0
            .catalog
            .lock()
            .unwrap_or_else(PoisonError::into_inner) =
            snapshot["models"].as_array().cloned().unwrap_or_default();
        let mut snapshot = snapshot;
        snapshot["versionAdvisory"] = json!({
            "status": "unknown",
            "currentVersion": version,
            "latestVersion": null,
            "updateCommand": null,
            "canUpdate": false,
            "canInstallVersion": false,
            "checkedAt": DateTimeUtc::from_millis(now).map(DateTimeUtc::format_iso),
            "message": null,
        });
        self.0.usage.lay_over(&mut snapshot);
        snapshot
    }

    fn restate(&self, shown: &mut Value) {
        if self.0.settings.enabled {
            self.0.usage.lay_over(shown);
        }
    }

    fn reported(&self, info: &Value) -> Option<Value> {
        Some(crate::usage::limits(info)["windows"].clone())
    }
}
