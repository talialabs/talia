//! One Claude instance's snapshot: upstream's `checkClaudeProviderStatus` and
//! `makePendingClaudeProvider` (`ClaudeProvider.ts`) with what `ClaudeDriver.ts`
//! stamps on them.

mod account;
mod models;
mod policy;
pub mod probe;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use async_trait::async_trait;
use serde_json::{Map, Value, json};
use talia_claude::catalog::Listed;
use talia_claude::models::Routes;
use talia_claude::{launch, settings};
use talia_claude_cli::Env;
use talia_kernel::{FolderCatalog, ProviderStatus};
use talia_prims::js;
use tokio::task::JoinSet;

use crate::config::Instance;
use crate::host::Host;
use crate::usage::{self, Limits};

/// The instance as the adapter sees it: its settings, the environment of its
/// processes and its Claude home. `Err` says why the entry does not read.
pub fn read(host: &Host, instance: &Instance) -> Result<settings::Instance, String> {
    let entry = serde_json::to_value(&instance.entry).map_err(|error| error.to_string())?;
    let (mut settings, variables) =
        settings::parse_instance(&entry).map_err(|error| error.to_string())?;
    // Either switch turns an instance off, and one that is off reads no files.
    settings.enabled = instance.enabled();
    let places = settings::Places {
        home: host.home(),
        managed: host.managed_dir.clone(),
    };
    Ok(settings::Instance::new(
        settings, &variables, &host.env, places,
    ))
}

const NOT_CHECKED: &str = "Claude provider status has not been checked in this session yet.";
const DISABLED: &str = "Claude is disabled in T3 Code settings.";
const NOT_FOUND: &str = "Claude Agent CLI (`claude`) was not found on PATH.";

/// What one check found, or what is shown until one has.
struct Found {
    installed: bool,
    version: Option<String>,
    status: &'static str,
    auth: Value,
    message: Option<String>,
    models: Vec<Value>,
    slash_commands: Vec<Value>,
    update_required: Vec<Value>,
    models_incomplete: bool,
    /// Only an instance that is signed in has limits.
    limits: Option<Reading>,
}

/// An account's limits and the display name the stream's overage bucket
/// belongs to.
type Reading = (Limits, Option<String>);

impl Found {
    fn unchecked(models: Vec<Value>, message: &str) -> Self {
        Self {
            installed: false,
            version: None,
            status: "warning",
            auth: json!({"status": "unknown"}),
            message: Some(message.to_owned()),
            models,
            slash_commands: Vec::new(),
            update_required: Vec::new(),
            models_incomplete: false,
            limits: None,
        }
    }
}

/// Claude's [`ProviderStatus`]. Every check reads the instance's files anew.
pub struct Status {
    host: Host,
    instance: Instance,
    /// The name the stream's overage bucket goes by, from the last reading.
    overage_included: Mutex<Option<String>>,
}

impl Status {
    /// `Err` says why the entry does not read.
    pub fn new(host: Host, instance: Instance) -> Result<Self, String> {
        read(&host, &instance)?;
        Ok(Self {
            host,
            instance,
            overage_included: Mutex::default(),
        })
    }

    fn read(&self) -> Option<settings::Instance> {
        read(&self.host, &self.instance).ok()
    }

    fn overage_included(&self) -> MutexGuard<'_, Option<String>> {
        self.overage_included
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    fn learn(&self, (limits, overage_included): Reading) -> Value {
        let failed = limits
            .unavailable
            .as_ref()
            .is_some_and(|unavailable| unavailable.reason == usage::Reason::ProbeFailed);
        if !failed {
            *self.overage_included() = overage_included;
        }
        json!(limits)
    }
}

#[async_trait]
impl ProviderStatus for Status {
    fn pending(&self, now: i64) -> Value {
        let manifest = self.host.models.manifest();
        self.read().map_or(Value::Null, |claude| {
            pending(manifest.listed(), &self.instance, &claude, now)
        })
    }

    async fn check(&self, now: i64) -> Value {
        let routes = self.host.models.routes(self.instance.id.as_str());
        // However the check ends, turns need not wait for it any more.
        let _settles = Settles(Arc::clone(&routes));
        // A download goes on beside the check, which uses what is at hand.
        let models = Arc::clone(&self.host.models);
        tokio::spawn(async move {
            models.refresh().await;
        });
        let Some(claude) = self.read() else {
            return self.pending(now);
        };
        let manifest = self.host.models.manifest();
        let listed = manifest.listed();
        let (mut snapshot, reading) =
            check(&self.host, &self.instance, listed, &routes, &claude, now).await;
        if let Some(reading) = reading {
            snapshot["usageLimits"] = self.learn(reading);
        }
        snapshot
    }

    async fn limits(&self, now: i64) -> Option<Value> {
        let claude = self.read()?;
        Some(self.learn(limits(&self.host, &claude, now).await))
    }

    fn reported(&self, info: &Value) -> Option<Value> {
        let window = usage::event_window(info, self.overage_included().as_deref())?;
        Some(json!([window]))
    }

    async fn folder(&self, cwd: &str, machine: &Value) -> Option<FolderCatalog> {
        let commands = &machine["slashCommands"];
        Some(folder(&self.host, self.read()?, cwd, commands).await)
    }
}

struct Settles(Arc<Routes>);

impl Drop for Settles {
    fn drop(&mut self) {
        self.0.settle();
    }
}

/// The snapshot of an instance before its first check.
fn pending(listed: &[Listed], instance: &Instance, claude: &settings::Instance, now: i64) -> Value {
    let message = if instance.enabled() {
        NOT_CHECKED
    } else {
        DISABLED
    };
    let models = models::with_custom(models::all(listed, now), &claude.settings.custom_models);
    snapshot(instance, claude, Found::unchecked(models, message))
}

/// Runs the CLI and says what the instance can do.
async fn check(
    host: &Host,
    instance: &Instance,
    listed: &[Listed],
    routes: &Routes,
    claude: &settings::Instance,
    now: i64,
) -> (Value, Option<Reading>) {
    if !instance.enabled() {
        return (pending(listed, instance, claude, now), None);
    }
    let mut found = look(host, listed, routes, claude, now).await;
    let limits = found.limits.take();
    let checked = snapshot(instance, claude, found);
    (enrich(checked, now), limits)
}

/// The limits alone, for when somebody asks for them again.
async fn limits(host: &Host, claude: &settings::Instance, now: i64) -> Reading {
    let auth_env = launch_auth_env(host, &claude.settings.launch_args);
    let executable = &claude.settings.binary_path;
    let ask = probe::Ask::Usage;
    let answer = probe::ask(host, executable, &claude.env, auth_env, None, ask).await;
    read_usage(answer.ok().and_then(|answer| answer.usage), now)
}

/// `probeClaudeWorkspaceSnapshot`: the skills and commands of one folder.
/// `machine` are the commands found outside of any.
async fn folder(
    host: &Host,
    claude: settings::Instance,
    cwd: &str,
    machine: &Value,
) -> FolderCatalog {
    // A folder that is gone never answers; to call it pending would have the
    // web app ask for ever.
    let exists = tokio::fs::try_exists(cwd).await.unwrap_or(true);
    let commands = async {
        if !exists {
            return None;
        }
        let auth_env = launch_auth_env(host, &claude.settings.launch_args);
        let executable = &claude.settings.binary_path;
        let (folder, ask) = (Some(Path::new(cwd)), probe::Ask::Commands);
        probe::ask(host, executable, &claude.env, auth_env, folder, ask)
            .await
            .ok()
    }
    .await;
    let cwd = cwd.to_owned();
    let skills = tokio::task::spawn_blocking(move || claude.skills(Some(&cwd))).await;
    let commands = commands.map(|answer| slash_commands(&answer.commands));
    FolderCatalog {
        skills: json!(skills.unwrap_or_default()),
        pending: exists && commands.is_none(),
        models: None,
        models_pending: false,
        slash_commands: match commands {
            Some(commands) => commands.into(),
            None => with_compact(machine),
        },
    }
}

/// The machine's commands, which have `/compact` once a check has ended.
fn with_compact(machine: &Value) -> Value {
    match machine.as_array() {
        Some(commands) if !commands.is_empty() => machine.clone(),
        _ => slash_commands(&[]).into(),
    }
}

fn read_usage(usage: Option<Value>, now: i64) -> Reading {
    let checked_at = crate::iso(now);
    match usage {
        Some(usage) => usage::response_limits(&usage, &checked_at),
        None => (usage::failed(&checked_at), None),
    }
}

async fn look(
    host: &Host,
    catalog: &[Listed],
    routes: &Routes,
    claude: &settings::Instance,
    now: i64,
) -> Found {
    let cli_env = claude.env.clone();
    let executable = claude.settings.binary_path.clone();
    let custom = &claude.settings.custom_models;
    let auth_env = launch_auth_env(host, &claude.settings.launch_args);
    let launch_base_url = auth_env
        .get("ANTHROPIC_BASE_URL")
        .and_then(Value::as_str)
        .map(str::to_owned);

    // Asked while `--version` runs; dropping the set ends the session.
    let mut session = JoinSet::new();
    {
        let (host, executable, cli_env) = (host.clone(), executable.clone(), cli_env.clone());
        session.spawn(async move {
            probe::ask(
                &host,
                &executable,
                &cli_env,
                auth_env,
                None,
                probe::Ask::Everything,
            )
            .await
        });
    }

    let all = || models::with_custom(models::all(catalog, now), custom);
    let broken = |installed: bool, message: &str| Found {
        installed,
        status: "error",
        ..Found::unchecked(all(), message)
    };
    let version = match probe::version(host, &executable, &cli_env).await {
        probe::Version::Ran(version) => version,
        probe::Version::NotFound => return broken(false, NOT_FOUND),
        probe::Version::NotStarted => {
            return broken(true, "Failed to execute Claude Agent CLI health check.");
        }
        probe::Version::TimedOut => {
            return broken(
                true,
                "Claude Agent CLI is installed but failed to run. Timed out while running command.",
            );
        }
        probe::Version::Failed => {
            return broken(true, "Claude Agent CLI is installed but failed to run.");
        }
    };
    let answer = match session.join_next().await {
        Some(Ok(answer)) => answer,
        _ => Err(probe::Failure::Failed),
    };

    let (reported, has_other) = match &answer {
        Ok(answer) => models::reported(catalog, custom, &answer.models),
        Err(_) => (Vec::new(), false),
    };
    let mut runnable = models::for_version(catalog, version.as_deref(), now);
    runnable.extend(reported);
    let mut listed = models::with_custom(runnable, custom);
    if let Ok(probe::Answer {
        settings: Some(settings),
        ..
    }) = &answer
    {
        listed = models::cap_efforts(catalog, listed, settings);
    }
    let commands = answer.as_ref().map_or(&[][..], |answer| &answer.commands);
    let mut found = Found {
        installed: true,
        version: version.clone(),
        status: "warning",
        auth: json!({"status": "unknown"}),
        message: None,
        models: listed,
        slash_commands: slash_commands(commands),
        update_required: models::update_required(catalog, version.as_deref(), now),
        models_incomplete: false,
        limits: None,
    };
    let answer = match answer {
        Ok(answer) => answer,
        Err(probe::Failure::TimedOut) => {
            let seconds = host.timeouts.initialize.as_secs_f64();
            found.message = Some(format!(
                "Timed out after {seconds}s while checking Claude account status."
            ));
            return found;
        }
        Err(probe::Failure::Failed) => {
            found.message = Some("Claude Agent CLI failed while checking account status.".into());
            return found;
        }
    };
    // Turns are sent the ids this CLI lists, in folders whose settings read
    // them as the probe's folder does.
    let probed_in = host.state_dir.display().to_string();
    let key = claude.model_settings_key(Some(&probed_in));
    routes.record(answer.models.clone(), key);

    // The account fields cannot vouch for credentials of another endpoint.
    let base_url = match &answer.settings {
        Some(settings) => settings["effective"]["env"]["ANTHROPIC_BASE_URL"]
            .as_str()
            .map(str::to_owned),
        None => launch_base_url,
    }
    .or_else(|| claude.own_settings_env(None, "ANTHROPIC_BASE_URL"))
    .or_else(|| settings::var(&cli_env, "ANTHROPIC_BASE_URL").map(str::to_owned));
    let endpoint = account::custom_endpoint(base_url.as_deref());
    if endpoint.is_none() && !account::signed_in(&answer) {
        found.status = "error";
        found.auth = json!({"status": "unauthenticated"});
        found.message = Some(signed_out_message(host, &cli_env));
        return found;
    }
    found.status = "ready";
    found.limits = Some(read_usage(answer.usage.clone(), now));
    found.auth = account::describe(&answer, endpoint.as_deref());
    found.message = models::upgrade_message(catalog, version.as_deref());
    found.models_incomplete = endpoint.is_some() && !has_other;
    found
}

/// The key, token and endpoint of a `--settings` launch argument that holds for
/// the whole machine, which chats apply. Nothing else of it is taken: hooks or
/// helpers could run code.
fn launch_auth_env(host: &Host, launch_args: &str) -> probe::AuthEnv {
    let mut auth = Map::new();
    let value = launch::flags(launch_args)
        .swap_remove("settings")
        .flatten()
        .unwrap_or_default();
    let value = js::trim(&value);
    let home = host.home();
    let machine_wide = value.starts_with('{')
        || (!value.is_empty() && PathBuf::from(launch::expand_home(value, &home)).is_absolute());
    if !machine_wide {
        return auth;
    }
    let Ok(Some(settings)) = launch::settings(launch_args, None, &home) else {
        return auth;
    };
    for name in [
        "ANTHROPIC_API_KEY",
        "ANTHROPIC_AUTH_TOKEN",
        "ANTHROPIC_BASE_URL",
    ] {
        if let Some(value @ Value::String(_)) = settings.get("env").and_then(|env| env.get(name)) {
            auth.insert(name.to_owned(), value.clone());
        }
    }
    auth
}

fn signed_out_message(host: &Host, cli_env: &Env) -> String {
    let Some(directory) = settings::var(cli_env, "CLAUDE_CONFIG_DIR") else {
        return "Claude Code is not signed in. Sign in to Claude Code in this provider's settings, or run `claude auth login`, then try again.".to_owned();
    };
    let quote = |text: &str| talia_json::stringify(&Value::String(text.to_owned()));
    let cwd = launch::resolve(None, &host.state_dir.display().to_string());
    format!(
        "Claude could not authenticate. Sign in to Claude Code in this provider's settings, or run `claude auth login` on this environment's machine from {}, with CLAUDE_CONFIG_DIR set to {}, then start a new thread. For API-key authentication, check this instance's configured credentials.",
        quote(&cwd.display().to_string()),
        quote(directory),
    )
}

/// `/compact` and the CLI's commands, one of each name whatever its case.
fn slash_commands(commands: &[Value]) -> Vec<Value> {
    let text = |value: &Value| {
        value
            .as_str()
            .map(js::trim)
            .filter(|text| !text.is_empty())
            .map(str::to_owned)
    };
    let compact = json!({
        "name": "compact",
        "description": "Summarize the conversation and reduce context usage",
    });
    let parsed = commands.iter().filter_map(|command| {
        let mut out = json!({"name": text(&command["name"])?});
        if let Some(description) = text(&command["description"]) {
            out["description"] = description.into();
        }
        if let Some(hint) = text(&command["argumentHint"]) {
            out["input"] = json!({"hint": hint});
        }
        Some(out)
    });
    let mut listed: Vec<(String, Value)> = Vec::new();
    for command in std::iter::once(compact).chain(parsed) {
        let key = js::to_lower_case(command["name"].as_str().unwrap_or(""));
        match listed.iter_mut().find(|(name, _)| *name == key) {
            None => listed.push((key, command)),
            Some((_, kept)) => {
                for field in ["description", "input"] {
                    if kept.get(field).is_none()
                        && let Some(value) = command.get(field)
                    {
                        kept[field] = value.clone();
                    }
                }
            }
        }
    }
    listed.into_iter().map(|(_, command)| command).collect()
}

fn snapshot(instance: &Instance, claude: &settings::Instance, found: Found) -> Value {
    let enabled = instance.enabled();
    let mut out = json!({
        "displayName": "Claude",
        "continuation": {"groupKey": claude.continuation_key()},
        "showInteractionModeToggle": true,
        "reportsContextWindow": true,
        "investigatesCheckout": true,
        "setup": {
            "canAuthenticate": true,
            // Anthropic's script installs the command, not a path of one's own.
            "canInstall": matches!(claude.settings.binary_path.trim(), "" | "claude"),
        },
        "enabled": enabled,
        "installed": found.installed,
        "version": found.version,
        "status": if enabled { found.status } else { "disabled" },
        "auth": found.auth,
        "models": found.models,
        "slashCommands": found.slash_commands,
        "skills": [],
    });
    if let Some(message) = found.message {
        out["message"] = message.into();
    }
    if found.models_incomplete {
        out["modelsIncomplete"] = true.into();
    }
    if !found.update_required.is_empty() {
        out["updateRequiredModels"] = found.update_required.into();
    }
    out
}

/// What upstream adds to a checked snapshot of an instance that is on. talia
/// asks nobody for the newest release, as upstream does with update checks off.
fn enrich(mut snapshot: Value, now: i64) -> Value {
    let version = snapshot["version"].as_str().map(str::to_owned);
    snapshot["versionAdvisory"] = json!({
        "status": "unknown",
        "currentVersion": version,
        "latestVersion": null,
        "updateCommand": null,
        "canUpdate": false,
        "canInstallVersion": false,
        "checkedAt": crate::iso(now),
        "message": null,
    });
    if snapshot["installed"] == true {
        snapshot["compatibilityAdvisory"] = policy::advisory(version.as_deref());
    }
    snapshot
}
