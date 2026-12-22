//! What the provider list says about an instance (`status.ts`): whether `pi`
//! runs, whether it has a model it can use, and what it offers.

use std::collections::HashSet;
use std::io;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_acp_registry::snapshot::with_custom;
use talia_kernel::{FolderCatalog, ProviderStatus};
use talia_prims::datetime::DateTimeUtc;
use talia_prims::timeout;
use talia_provider::ProviderAdapter as _;

use crate::adapter::{Instance, PiAdapter};
use crate::launch::{self, Env, Launch};
use crate::models;
use crate::rpc::{self, Connection, RpcError};
use crate::{commands, version};

const VERSION_TIMEOUT: Duration = Duration::from_secs(10);
const DISCOVERY_TIMEOUT: Duration = Duration::from_secs(30);
/// Of the listing without extensions, which titles are written with.
const TEXT_MODELS_TIMEOUT: Duration = Duration::from_secs(5);
const AUTH_TIMEOUT: Duration = Duration::from_secs(4);

const TRUST_ARGUMENTS: [&str; 4] = ["--approve", "-a", "--no-approve", "-na"];

const NOT_INSTALLED: &str = "Pi CLI (`pi`) is not installed or not on PATH. Install with `npm install -g --ignore-scripts @earendil-works/pi-coding-agent`.";
const NO_MODELS: &str = "Pi has no usable models. Run `pi` in a terminal and use /login, or configure an API key in ~/.pi/agent.";
const NO_DISCOVERY: &str = "Pi is available, but T3 Code could not refresh its models and commands. The live session will retry startup.";
const SLOW_DISCOVERY: &str = "Pi is available, but model and command discovery needs interactive input. The live session will handle it.";

struct Found {
    installed: bool,
    version: Option<String>,
    status: &'static str,
    auth: Value,
    message: Option<String>,
    models: Vec<Value>,
    /// Of Pi's default, which runs Pi's active model.
    default_capabilities: Value,
    commands: Vec<Value>,
    skills: Vec<Value>,
    no_text_generation: bool,
}

impl Found {
    fn without_discovery(
        installed: bool,
        version: Option<String>,
        status: &'static str,
        message: impl Into<String>,
    ) -> Self {
        Self {
            installed,
            version,
            status,
            auth: json!({ "status": "unknown" }),
            message: Some(message.into()),
            models: Vec::new(),
            default_capabilities: models::no_capabilities(),
            commands: Vec::new(),
            skills: Vec::new(),
            no_text_generation: false,
        }
    }
}

struct Inventory {
    state: Value,
    models: Value,
    commands: Value,
}

impl Instance {
    fn probe_env(&self) -> Env {
        let mut env = self.env.clone();
        env.insert("MISE_OFFLINE".into(), "1".into());
        env
    }

    /// A `pi` that answers a few questions and is stopped.
    fn ask(
        &self,
        launch_args: &[String],
        cwd: &Path,
        text_generation: bool,
    ) -> Result<(Connection, rpc::Events), RpcError> {
        let launch = Launch {
            launch_args,
            ephemeral: true,
            disable_extensions: text_generation,
            disable_tools: text_generation,
            short_lived: true,
            ..Launch::default()
        };
        let (args, env) = launch::build(&launch, &self.probe_env());
        let command = rpc::Command {
            program: &self.settings.binary_path,
            args: &args,
            env: &env,
            cwd: Some(cwd),
            marker: self.host.env.uuids.v4(),
        };
        Connection::spawn(&command, Arc::clone(&self.host.env.clock))
    }

    async fn inventory(&self, launch_args: &[String], cwd: &Path) -> Result<Inventory, RpcError> {
        let (connection, _events) = self.ask(launch_args, cwd, false)?;
        let inventory = async {
            let state = connection.request(json!({ "type": "get_state" })).await?;
            let models = connection
                .request(json!({ "type": "get_available_models" }))
                .await?;
            let commands = connection
                .request(json!({ "type": "get_commands" }))
                .await
                .unwrap_or(Value::Null);
            Ok(Inventory {
                state,
                models,
                commands,
            })
        }
        .await;
        connection.terminate().await;
        inventory
    }

    /// The models a `pi` without extensions lists; `None`: not learned.
    async fn text_models(&self, launch_args: &[String], cwd: &Path) -> Option<HashSet<String>> {
        let asked = async {
            let (connection, _events) = self.ask(launch_args, cwd, true)?;
            let listed = connection
                .request(json!({ "type": "get_available_models" }))
                .await;
            connection.terminate().await;
            listed
        };
        match timeout(&*self.host.env.clock, TEXT_MODELS_TIMEOUT, asked).await? {
            Ok(listed) => {
                let models = models::discovered(&listed, &Value::Null).ok()?;
                let slugs = models
                    .iter()
                    .filter_map(|it| it["slug"].as_str().map(str::to_owned));
                Some(slugs.collect())
            }
            // Pi exits before it answers when the arguments name a provider
            // that only an extension registers.
            Err(error) if matches!(error.operation(), "read" | "exit") => Some(HashSet::new()),
            Err(_) => None,
        }
    }

    /// `discoverPiViaRpc`.
    async fn discover(
        &self,
        launch_args: &[String],
        cwd: &Path,
        version: String,
    ) -> Result<Found, RpcError> {
        let listing = async {
            match self.inventory(launch_args, cwd).await {
                // A dialog at its start can never be answered, and Pi exits.
                // Trust is declined then, unless the user chose.
                Err(error)
                    if matches!(error.operation(), "read" | "exit")
                        && !launch_args
                            .iter()
                            .any(|it| TRUST_ARGUMENTS.contains(&it.as_str())) =>
                {
                    let mut declined = launch_args.to_vec();
                    declined.push("--no-approve".to_owned());
                    self.inventory(&declined, cwd).await
                }
                other => other,
            }
        };
        let (inventory, text_models) = tokio::join!(listing, self.text_models(launch_args, cwd));
        let inventory = inventory?;
        let mut found_models = models::discovered(&inventory.models, &inventory.state)?;
        let (commands, skills) = commands::discovered(&inventory.commands);
        if let Some(usable) = &text_models {
            for model in &mut found_models {
                if !model["slug"].as_str().is_some_and(|it| usable.contains(it)) {
                    model["supportsTextGeneration"] = false.into();
                }
            }
        }
        let active = &inventory.state["model"];
        let active = models::text(active, "provider").zip(models::text(active, "id"));
        let default_capabilities = active
            .and_then(|(provider, id)| {
                let slug = format!("{provider}/{id}");
                found_models.iter().find(|it| it["slug"] == slug.as_str())
            })
            .map_or_else(models::no_capabilities, |it| it["capabilities"].clone());
        let authenticated = !found_models.is_empty();
        let unavailable = active
            .filter(|(provider, _)| !found_models.iter().any(|it| it["subProvider"] == *provider));
        let message = if !authenticated {
            Some(NO_MODELS.to_owned())
        } else {
            match unavailable {
                Some((provider, id)) => Some(self.describe(launch_args, provider, id).await),
                None => None,
            }
        };
        Ok(Found {
            installed: true,
            version: Some(version),
            // Other models still work when only the default is unavailable.
            status: if authenticated { "ready" } else { "warning" },
            auth: json!({
                "status": if authenticated { "authenticated" } else { "unauthenticated" },
                "type": "pi",
            }),
            message,
            models: found_models,
            default_capabilities,
            commands: commands::with_builtins(commands),
            skills,
            no_text_generation: text_models.is_some_and(|it| it.is_empty()),
        })
    }

    /// Why Pi's active model cannot start a turn.
    async fn describe(&self, launch_args: &[String], provider: &str, id: &str) -> String {
        let label = format!("Pi default ({provider}/{id})");
        let unavailable = format!(
            "{label} uses {provider}, which has no available models in Pi. Choose another model, or check that provider's setup and the Pi launch arguments."
        );
        if launch_args.iter().any(|it| it == "--api-key") {
            return unavailable;
        }
        // Asks without refreshing or printing the credentials.
        let args = [
            "auth",
            "check",
            "--provider",
            provider,
            "--json",
            "--no-refresh",
        ]
        .map(str::to_owned);
        let env = self.probe_env();
        let command = rpc::Command {
            program: &self.settings.binary_path,
            args: &args,
            env: &env,
            cwd: None,
            marker: self.host.env.uuids.v4(),
        };
        let output = timeout(&*self.host.env.clock, AUTH_TIMEOUT, rpc::run(&command)).await;
        let missing = output.and_then(Result::ok).is_some_and(|output| {
            talia_json::parse(&output.stdout)
                .is_ok_and(|check| check["reason"] == "credentials_not_configured")
        });
        if missing {
            format!(
                "{label} has no credentials configured for {provider}. Choose another model, or run `pi` in a terminal and use /login or configure its API key."
            )
        } else {
            unavailable
        }
    }

    async fn find(&self) -> Found {
        let env = self.probe_env();
        let args = ["--version".to_owned()];
        let command = rpc::Command {
            program: &self.settings.binary_path,
            args: &args,
            env: &env,
            cwd: None,
            marker: self.host.env.uuids.v4(),
        };
        let output = match timeout(&*self.host.env.clock, VERSION_TIMEOUT, rpc::run(&command)).await
        {
            None => {
                let message = "Pi CLI is installed but timed out while running `pi --version`.";
                return Found::without_discovery(true, None, "error", message);
            }
            Some(Err(error)) if error.kind() == io::ErrorKind::NotFound => {
                return Found::without_discovery(false, None, "error", NOT_INSTALLED);
            }
            Some(Err(_)) => {
                let message = "Failed to execute Pi CLI health check.";
                return Found::without_discovery(true, None, "error", message);
            }
            Some(Ok(output)) => output,
        };
        if output.code != Some(0) {
            let message = "Pi CLI is installed but failed to run.";
            return Found::without_discovery(true, None, "error", message);
        }
        let Some(found) = version::parse(&format!("{}\n{}", output.stdout, output.stderr)) else {
            let message =
                "T3 Code could not determine the Pi version. Update Pi, then refresh its status.";
            return Found::without_discovery(true, None, "error", message);
        };
        // Releases rated broken keep what a session sets as the user's default,
        // so they are not asked anything.
        if let Some(message) = version::refusal(&found) {
            return Found::without_discovery(true, Some(found), "error", message);
        }
        let launch_args = match launch::resolve_launch_args(&self.settings.launch_args) {
            Ok(args) => args,
            Err(message) => {
                return Found::without_discovery(true, Some(found), "error", message);
            }
        };
        // Pi runs extensions' `session_start` where it starts; not in the home.
        let cwd = self.host.state_dir.join("pi").join("status-probe");
        if let Err(error) = tokio::fs::create_dir_all(&cwd).await {
            tracing::warn!(%error, "could not make the folder Pi is asked in");
        }
        let discovery = self.discover(&launch_args, &cwd, found.clone());
        match timeout(&*self.host.env.clock, DISCOVERY_TIMEOUT, discovery).await {
            Some(Ok(discovered)) => discovered,
            Some(Err(error)) => {
                tracing::warn!(operation = error.operation(), "Pi discovery failed");
                Found::without_discovery(true, Some(found), "ready", NO_DISCOVERY)
            }
            None => Found::without_discovery(true, Some(found), "ready", SLOW_DISCOVERY),
        }
    }
}

fn iso(now: i64) -> String {
    DateTimeUtc::from_millis(now)
        .map(DateTimeUtc::format_iso)
        .unwrap_or_default()
}

pub(crate) struct Status(pub Arc<Instance>);

impl Status {
    fn snapshot(&self, found: Found) -> Value {
        let settings = &self.0.settings;
        let adapter = PiAdapter(Arc::clone(&self.0));
        let default = json!({
            "slug": models::INHERIT,
            "name": "Pi default",
            "isCustom": false,
            "capabilities": found.default_capabilities,
        });
        let listed = std::iter::once(default).chain(found.models).collect();
        let mut out = json!({
            "displayName": "Pi",
            "continuation": { "groupKey": adapter.continuation_key() },
            "showInteractionModeToggle": false,
            "reportsContextWindow": true,
            "supportedRuntimeModes": ["approval-required", "auto-accept-edits", "full-access"],
            "setup": { "canAuthenticate": false, "canInstall": false },
            "enabled": settings.enabled,
            "installed": found.installed,
            "version": found.version,
            "status": if settings.enabled { found.status } else { "disabled" },
            "auth": found.auth,
            "models": with_custom(listed, &settings.custom_models, &models::no_capabilities()),
            "slashCommands": found.commands,
            "skills": found.skills,
        });
        if let Some(message) = found.message {
            out["message"] = message.into();
        }
        if found.no_text_generation {
            out["supportsTextGeneration"] = false.into();
        }
        out
    }
}

#[async_trait]
impl ProviderStatus for Status {
    fn pending(&self, _now: i64) -> Value {
        let message = if self.0.settings.enabled {
            "Checking Pi CLI availability..."
        } else {
            "Pi is disabled in T3 Code settings."
        };
        self.snapshot(Found::without_discovery(false, None, "warning", message))
    }

    async fn check(&self, now: i64) -> Value {
        if !self.0.settings.enabled {
            return self.pending(now);
        }
        let found = self.0.find().await;
        let (installed, version) = (found.installed, found.version.clone());
        let mut snapshot = self.snapshot(found);
        if installed {
            snapshot["compatibilityAdvisory"] = version::advisory(version.as_deref());
        }
        snapshot["versionAdvisory"] = json!({
            "status": "unknown",
            "currentVersion": version,
            "latestVersion": null,
            "updateCommand": null,
            "canUpdate": false,
            "canInstallVersion": false,
            "checkedAt": iso(now),
            "message": null,
        });
        snapshot
    }

    async fn folder(&self, cwd: &str, _machine: &Value) -> Option<FolderCatalog> {
        let instance = &self.0;
        if !instance.settings.enabled {
            return None;
        }
        let args = launch::resolve_launch_args(&instance.settings.launch_args).ok()?;
        let asked = async {
            let (connection, _events) = instance.ask(&args, Path::new(cwd), false)?;
            let listed = connection.request(json!({ "type": "get_commands" })).await;
            connection.terminate().await;
            listed
        };
        // A failed read must not replace a catalog that was usable.
        let listed = timeout(&*instance.host.env.clock, DISCOVERY_TIMEOUT, asked)
            .await?
            .ok()?;
        let (commands, skills) = commands::discovered(&listed);
        Some(FolderCatalog {
            skills: Value::Array(skills),
            slash_commands: Value::Array(commands::with_builtins(commands)),
            pending: false,
            models: None,
            models_pending: false,
        })
    }
}
