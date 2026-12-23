//! An instance in the provider list (`checkKiroProviderStatus`): whether
//! `kiro-cli` is there, who is signed in, and what the account offers.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use serde::Deserialize;
use serde_json::{Value, json};
use talia_acp::runtime::{Launch, Runtime};
use talia_acp_registry::command::{Broken, Ended, to_end};
use talia_acp_registry::sessions::Deaf;
use talia_claude::settings::var;
use talia_claude_cli::executable::parse_version;
use talia_claude_cli::handlers::StderrHandler;
use talia_claude_cli::transport::{Connection, ProcessControl};
use talia_claude_cli::{Command, Env, Error, Spawner};
use talia_kernel::ProviderStatus;
use talia_prims::datetime::DateTimeUtc;
use talia_prims::js::trim;
use talia_prims::{Clock, clock};

use crate::flavor;
use crate::models;
use crate::settings::Instance;

/// How long `--version` may take.
const VERSION: Duration = Duration::from_secs(10);
/// How long every other question may take.
const ANSWER: Duration = Duration::from_secs(10);
const MOST_OUTPUT: usize = 8 * 1024 * 1024;

/// Kiro's own id for "Kiro default", by instance, as the last check learnt it.
#[derive(Default)]
pub struct Defaults(Mutex<HashMap<String, String>>);

impl Defaults {
    #[must_use]
    pub fn get(&self, instance: &str) -> String {
        let known = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let found = known.get(instance);
        found.map_or_else(|| models::FALLBACK_DEFAULT.to_owned(), Clone::clone)
    }

    pub fn set(&self, instance: &str, model: String) {
        let mut known = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        known.insert(instance.to_owned(), model);
    }
}

/// Starts the agent of one question, and ends it when the question does,
/// answered or given up.
struct OneOff<'a> {
    spawner: &'a dyn Spawner,
    started: Mutex<Option<Arc<dyn ProcessControl>>>,
}

impl Spawner for OneOff<'_> {
    fn spawn(
        &self,
        command: &Command,
        stderr: Option<Arc<dyn StderrHandler>>,
    ) -> Result<Connection, Error> {
        let connection = self.spawner.spawn(command, stderr)?;
        let mut started = self.started.lock().unwrap_or_else(PoisonError::into_inner);
        *started = Some(Arc::clone(&connection.control));
        Ok(connection)
    }
}

impl Drop for OneOff<'_> {
    fn drop(&mut self) {
        let mut started = self.started.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(process) = started.take() {
            process.kill();
        }
    }
}

struct Found {
    installed: bool,
    version: Option<String>,
    status: &'static str,
    auth: Value,
    message: Option<&'static str>,
    listed: Option<Vec<Value>>,
    agents: Option<Value>,
}

impl Found {
    fn without_account(
        installed: bool,
        version: Option<String>,
        status: &'static str,
        message: &'static str,
    ) -> Self {
        Self {
            installed,
            version,
            status,
            auth: json!({"status": "unknown"}),
            message: Some(message),
            listed: None,
            agents: None,
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Whoami {
    account_type: Option<String>,
    email: Option<String>,
}

/// Who `whoami --format json` says is signed in. `{"account":null}` with a
/// failure is nobody; an Identity Center sign-in adds plain text after the
/// first line.
fn account(answer: Option<&Ended>, env: &Env) -> Value {
    let Some(answer) = answer else {
        return json!({"status": "unknown"});
    };
    if answer.code != 0 {
        let status = if answer.output.contains(r#""account":null"#) {
            "unauthenticated"
        } else {
            "unknown"
        };
        return json!({"status": status});
    }
    let first = answer.output.trim_start().split('\n').next().unwrap_or("");
    let whoami: Option<Whoami> = serde_json::from_str(trim(first)).ok();
    let by_key = whoami
        .as_ref()
        .is_some_and(|it| it.account_type.as_deref() == Some("ApiKey"))
        || var(env, "KIRO_API_KEY").is_some_and(|key| !trim(key).is_empty());
    if by_key {
        return json!({"status": "authenticated", "type": "api_key", "label": "Kiro API key"});
    }
    let mut auth = json!({"status": "authenticated", "label": "Kiro account"});
    if let Some(email) = whoami.and_then(|it| it.email)
        && !email.is_empty()
    {
        auth["email"] = json!(email);
    }
    auth
}

pub struct Status {
    pub id: String,
    pub instance: Arc<Instance>,
    pub defaults: Arc<Defaults>,
    pub spawner: Arc<dyn Spawner>,
    pub clock: Arc<dyn Clock>,
    /// Where the server runs; the agents are asked for there.
    pub cwd: String,
}

impl Status {
    /// The environment of a check. A short run could start Kiro's updater and
    /// cut it off, which leaves half an installer behind.
    fn env(&self) -> Env {
        let mut env = self.instance.env.clone();
        for name in ["MISE_OFFLINE", "KIRO_NO_AUTO_UPDATE"] {
            env.insert(name.into(), "1".into());
        }
        env
    }

    async fn run(&self, args: &[&str], within: Duration) -> Result<Ended, Broken> {
        let program = Path::new(&self.instance.binary);
        let env = self.env();
        let ended = to_end(program, args, &env, within, MOST_OUTPUT, &*self.clock).await?;
        if ended.more {
            return Err(Broken::Failed);
        }
        Ok(ended)
    }

    async fn models(&self) -> Option<Vec<Value>> {
        let args = ["chat", "--list-models", "--format", "json"];
        let answer = self.run(&args, ANSWER).await.ok()?;
        if answer.code != 0 {
            return None;
        }
        models::listed(&answer.output)
    }

    /// Asks with `initialize` and `_kiro/config/template` and nothing more, so
    /// that no session is stored and no MCP server starts.
    async fn agents(&self) -> Option<Value> {
        let asked = async {
            let process = OneOff {
                spawner: &*self.spawner,
                started: Mutex::default(),
            };
            let launch = Launch {
                command: flavor::command(&self.instance, self.env(), &self.cwd),
                client_info: json!({"name": "t3-code-provider-probe", "version": "0.0.0"}),
                client_capabilities: flavor::client_capabilities(),
                auth_method: None,
                authenticate_eagerly: false,
                prefer_resume: false,
                cwd: self.cwd.clone(),
                mcp_servers: Vec::new(),
                additional_directories: Vec::new(),
            };
            let clock = Arc::clone(&self.clock);
            let runtime = Runtime::start(&process, launch, clock, Arc::new(Deaf)).await;
            let runtime = runtime.ok()?;
            let template = runtime.request("_kiro/config/template", json!({})).await;
            models::agents(&template.ok()?)
        };
        clock::timeout(&*self.clock, ANSWER, asked).await.flatten()
    }

    async fn found(&self) -> Found {
        let version = match self.run(&["--version"], VERSION).await {
            Ok(answer) => answer,
            Err(broken) => {
                let missing = broken == Broken::NotFound;
                let message = if missing {
                    "Kiro CLI (`kiro-cli`) is not installed or not on PATH."
                } else {
                    "Failed to run `kiro-cli --version`."
                };
                return Found::without_account(!missing, None, "error", message);
            }
        };
        if version.code != 0 {
            let message = "Kiro CLI is installed but failed to run.";
            return Found::without_account(true, None, "error", message);
        }
        let version = parse_version(&format!("{}\n{}", version.output, version.complaint));
        let whoami = self.run(&["whoami", "--format", "json"], ANSWER).await;
        let auth = account(whoami.ok().as_ref(), &self.instance.env);
        let mut found = Found {
            installed: true,
            version,
            status: "warning",
            message: Some("Could not confirm the Kiro sign-in. Run `kiro-cli whoami` to check."),
            auth,
            listed: None,
            agents: None,
        };
        match found.auth["status"].as_str() {
            Some("unauthenticated") => {
                found.status = "error";
                found.message =
                    Some("Kiro CLI is installed but not signed in. Run `kiro-cli login`.");
            }
            // Signed out, `--list-models` would start a browser sign-in, so
            // both questions wait for an account.
            Some("authenticated") => {
                (found.listed, found.agents) = tokio::join!(self.models(), self.agents());
                found.status = "ready";
                found.message = None;
            }
            _ => {}
        }
        found
    }

    /// `defer`: see [`ProviderStatus::check_deferring`].
    async fn checked(&self, now: i64, defer: bool) -> Value {
        if !self.instance.enabled {
            return self.pending(now);
        }
        let found = self.found().await;
        let snapshot = self.snapshot(found, now);
        // A failure that is not shown leaves the default model alone.
        if !(defer
            && snapshot["status"] == "error"
            && snapshot["auth"]["status"] != "unauthenticated")
        {
            let offered = snapshot["models"].as_array().map_or(&[][..], Vec::as_slice);
            self.defaults.set(&self.id, models::default_id(offered));
        }
        snapshot
    }

    fn snapshot(&self, found: Found, now: i64) -> Value {
        let listed = found.listed.unwrap_or_else(models::built_in);
        let offered = models::offered(listed, &self.instance.custom_models, found.agents.as_ref());
        let enabled = self.instance.enabled;
        let checked = DateTimeUtc::from_millis(now).map(|at| at.format_iso());
        let mut shown = json!({
            "displayName": "Kiro",
            "showInteractionModeToggle": false,
            "supportedRuntimeModes": ["approval-required", "full-access"],
            "enabled": enabled,
            "installed": found.installed,
            "version": found.version,
            "status": if enabled { found.status } else { "disabled" },
            "auth": found.auth,
            "setup": {"canAuthenticate": false, "canInstall": false},
            "models": offered,
            // `/compact` runs `_kiro/session/compact`.
            "slashCommands": [{
                "name": "compact",
                "description": "Summarize the conversation and reduce context usage",
            }],
            "skills": [],
            "versionAdvisory": {
                "status": "unknown",
                "currentVersion": found.version,
                "latestVersion": null,
                "updateCommand": null,
                "canUpdate": false,
                "canInstallVersion": false,
                "checkedAt": checked.unwrap_or_default(),
                "message": null,
            },
            "continuation": {"groupKey": format!("{}:instance:{}", crate::DRIVER, self.id)},
        });
        if let Some(message) = found.message {
            shown["message"] = json!(message);
        }
        shown
    }
}

#[async_trait]
impl ProviderStatus for Status {
    fn pending(&self, now: i64) -> Value {
        let message = if self.instance.enabled {
            "Checking Kiro CLI availability..."
        } else {
            "Kiro is disabled in T3 Code settings."
        };
        let found = Found::without_account(false, None, "warning", message);
        self.snapshot(found, now)
    }

    async fn check(&self, now: i64) -> Value {
        self.checked(now, false).await
    }

    async fn check_deferring(&self, now: i64) -> Value {
        self.checked(now, true).await
    }
}
