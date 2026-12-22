//! An instance in the provider list (`checkAntigravityProvider`).

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_acp::error::{AcpError, METHOD_NOT_FOUND};
use talia_acp::flavor::Rewrite;
use talia_acp::js::Object;
use talia_acp::runtime::{Launch, Listener, Runtime, choices};
use talia_acp::wire::Later;
use talia_claude_cli::Spawner;
use talia_kernel::ProviderStatus;
use talia_prims::{Clock, clock};

use crate::catalog::{Catalog, Known};
use crate::flavor::{DRIVER, client_info, needs_sign_in};
use crate::launch::Instance;
use crate::managed::{self, Runtimes};
use crate::normalize::Reports;
use crate::version;

/// How long `--version` may take.
const VERSION: Duration = Duration::from_secs(30);
/// How long the agent has to say what the account offers.
const PROBE: Duration = Duration::from_secs(60);
/// The agent is not asked again sooner: each start unpacks a lot.
const PROBE_AGAIN_MS: i64 = 5 * 60_000;

pub struct Status {
    pub id: String,
    pub instance: Arc<Instance>,
    pub catalog: Arc<Catalog>,
    pub spawner: Arc<dyn Spawner>,
    pub clock: Arc<dyn Clock>,
    pub runtimes: Arc<Runtimes>,
    pub found: Mutex<Found>,
}

/// What earlier checks found out.
#[derive(Default)]
pub struct Found {
    version: Option<(PathBuf, Option<std::time::SystemTime>, String)>,
    probed_at: Option<i64>,
}

struct Checked {
    /// The `agy` on PATH is one that works, so there is nothing to install.
    on_path: bool,
    installed: bool,
    version: Option<String>,
    error: Option<String>,
}

/// The listener of a session that is opened only to look at it.
struct Look(Mutex<Reports>);

impl Listener for Look {
    fn update(&self, _runtime: &Arc<Runtime>, mut params: Object) -> Option<Later> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .update(&mut params);
        None
    }

    fn request(&self, runtime: &Arc<Runtime>, id: Value, method: &str, _params: Object) {
        let text = format!("Method not found: {method}");
        runtime.respond(id, Err(AcpError::request(METHOD_NOT_FOUND, text)));
    }

    fn closed(&self, _runtime: &Arc<Runtime>, _error: &AcpError) {}
}

impl Status {
    async fn version(&self, program: &Path) -> Option<String> {
        let changed = std::fs::metadata(program)
            .and_then(|info| info.modified())
            .ok();
        let found = |found: &Found| {
            let (path, at, version) = found.version.as_ref()?;
            (path == program && *at == changed).then(|| version.clone())
        };
        let known = found(&self.found.lock().unwrap_or_else(PoisonError::into_inner));
        if known.is_some() {
            return known;
        }
        let command = self.instance.version_command(program);
        let output = tokio::process::Command::new(&command.program)
            .args(&command.args)
            .env_clear()
            .envs(&command.env)
            .stdin(std::process::Stdio::null())
            .kill_on_drop(true)
            .output();
        let output = clock::timeout(&*self.clock, VERSION, output).await?.ok()?;
        let text = String::from_utf8_lossy(&output.stdout).into_owned();
        let text = talia_prims::js::trim(&text);
        version::parse(text)?;
        let text = text
            .strip_prefix('v')
            .or(text.strip_prefix("agy_acp_server_"))
            .unwrap_or(text);
        self.found
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .version = Some((program.to_owned(), changed, text.to_owned()));
        Some(text.to_owned())
    }

    async fn look(&self) -> Result<(), AcpError> {
        let folder = self.instance.profile.join("talia-probe");
        let (instance, cwd) = (Arc::clone(&self.instance), folder.clone());
        let command = tokio::task::spawn_blocking(move || {
            let mut command = instance.command(&cwd, &[], None)?;
            // Without a display the agent says that nobody is signed in,
            // instead of opening a browser on this machine.
            for name in ["DISPLAY", "WAYLAND_DISPLAY"] {
                command.env.remove(std::ffi::OsStr::new(name));
            }
            std::fs::create_dir_all(&cwd).map_err(|error| error.to_string())?;
            Ok::<_, String>(command)
        });
        let command = command
            .await
            .map_err(|error| error.to_string())
            .and_then(|command| command)
            .map_err(|detail| AcpError::Spawn {
                command: "agy".to_owned(),
                detail,
            })?;
        let launch = Launch {
            command,
            client_info: client_info(),
            client_capabilities: json!({
                "fs": {"readTextFile": false, "writeTextFile": false},
                "terminal": false,
                "session": {"notices": {}, "compaction": {}},
            }),
            auth_method: Some(self.instance.auth_method.clone()),
            authenticate_eagerly: true,
            prefer_resume: true,
            cwd: folder.display().to_string(),
            mcp_servers: Vec::new(),
            additional_directories: Vec::new(),
        };
        let ear = Arc::new(Look(Mutex::new(Reports::new(Arc::clone(&self.catalog)))));
        let runtime = Runtime::start(&*self.spawner, launch, Arc::clone(&self.clock), ear).await?;
        let looked = self.look_at(&runtime).await;
        runtime.kill();
        looked
    }

    async fn look_at(&self, runtime: &Arc<Runtime>) -> Result<(), AcpError> {
        runtime.open(None, None).await?;
        let options = runtime.config_options();
        self.catalog.learn(&options, &runtime.modes(), true);
        // The agent says only of the selected model how it can think.
        let model = options
            .iter()
            .find(|option| option["id"] == "model")
            .cloned();
        let model = model.unwrap_or_default();
        let current = model["currentValue"].as_str().unwrap_or("");
        for choice in choices(&model) {
            let Some(slug) = choice["value"].as_str().filter(|slug| *slug != current) else {
                continue;
            };
            if runtime
                .set_config_option("model", &json!(slug))
                .await
                .is_ok()
            {
                self.catalog.learn_levels(slug, &runtime.config_options());
            }
        }
        if !current.is_empty() {
            // Some releases remember the last choice for the next session.
            let _ = runtime.set_config_option("model", &json!(current)).await;
        }
        Ok(())
    }

    async fn checked(&self, now: i64) -> Checked {
        let failed = |installed: bool, version: Option<String>, error: String| Checked {
            on_path: false,
            installed,
            version,
            error: Some(error),
        };
        if let Some(issue) = self.instance.issue() {
            return failed(true, None, issue.to_owned());
        }
        let mut program = match self.instance.executable() {
            Ok(program) => program,
            Err(error) => return failed(false, None, error.to_owned()),
        };
        let mut found = self.version(&program).await;
        let serves = |version: &Option<String>| {
            version.as_ref().is_none_or(|version| {
                version::is_at_least(version::parse(version), version::OPEN_MODEL_ACCESS)
            })
        };
        let on_path = self.instance.on_path();
        if on_path.as_ref() == Some(&program) {
            // A PATH program that cannot be used gives way to the managed one.
            self.runtimes.note(&program, serves(&found));
            if !serves(&found)
                && let Ok(other) = self.instance.executable()
                && other != program
            {
                program = other;
                found = self.version(&program).await;
            }
        }
        let on_path = on_path.is_some_and(|it| self.runtimes.noted(&it) == Some(true));
        if let Some(version) = &found
            && !serves(&found)
        {
            let error = format!(
                "Antigravity {version} only serves allowlisted editors, not T3 Code. Update the Antigravity executable at {} to 1.5.1 or newer, then retry.",
                program.display()
            );
            return failed(true, found, error);
        }
        if self.catalog.known().models.is_empty() {
            let due = {
                let mut found = self.found.lock().unwrap_or_else(PoisonError::into_inner);
                let due = found.probed_at.is_none_or(|at| now - at >= PROBE_AGAIN_MS);
                if due {
                    found.probed_at = Some(now);
                }
                due
            };
            if due {
                match clock::timeout(&*self.clock, PROBE, self.look()).await {
                    Some(Err(error)) if needs_sign_in(&error) => self.catalog.signed_out(),
                    Some(Err(error)) => {
                        tracing::warn!(%error, "Antigravity did not open a session")
                    }
                    None => tracing::warn!("Antigravity did not open a session in time"),
                    Some(Ok(())) => {}
                }
            }
        }
        Checked {
            on_path,
            installed: true,
            version: found,
            error: None,
        }
    }

    fn snapshot(
        &self,
        checked: &Checked,
        known: Known,
        message: Option<String>,
        status: &str,
    ) -> Value {
        let mut modes = vec!["approval-required", "auto-accept-edits"];
        if known.has_auto {
            modes.push("auto");
        }
        modes.push("full-access");
        let auth = match known.signed_in {
            Some(true) => "authenticated",
            Some(false) => "unauthenticated",
            None => "unknown",
        };
        let offered = |list: Vec<Value>| if checked.installed { list } else { Vec::new() };
        let mut shown = json!({
            "displayName": "Antigravity",
            "supportsConversationRollback": true,
            "showInteractionModeToggle": false,
            "supportedRuntimeModes": modes,
            "enabled": self.instance.enabled,
            "installed": checked.installed,
            "version": checked.version,
            "status": status,
            "auth": {"status": auth, "type": self.instance.auth_method},
            // Signing in does not work through this server yet.
            "setup": {
                "canAuthenticate": false,
                "canInstall": managed::is_supported()
                    && self.instance.binary.is_empty()
                    && !checked.on_path,
            },
            "models": offered(known.models),
            "slashCommands": offered(known.commands),
            "skills": [],
            "supportsTextGeneration": false,
            "investigatesCheckout": false,
            "workspaceSnapshots": [],
            "continuation": {"groupKey": format!("{DRIVER}:instance:{}", self.id)},
        });
        if let Some(message) = message {
            shown["message"] = json!(message);
        }
        shown
    }
}

#[async_trait]
impl ProviderStatus for Status {
    fn pending(&self, _now: i64) -> Value {
        let known = self.catalog.known();
        let checked = Checked {
            on_path: false,
            installed: false,
            version: None,
            error: None,
        };
        let (message, status) = if self.instance.enabled {
            ("Checking Antigravity availability.", "warning")
        } else {
            ("Antigravity is disabled in T3 Code settings.", "disabled")
        };
        self.snapshot(&checked, known, Some(message.to_owned()), status)
    }

    async fn check(&self, now: i64) -> Value {
        if !self.instance.enabled {
            return self.pending(now);
        }
        let checked = self.checked(now).await;
        let known = self.catalog.known();
        let signed_in = known.signed_in == Some(true);
        let by_browser = self.instance.auth_method.starts_with("oauth-");
        let message = checked
            .error
            .clone()
            .or_else(|| match (known.signed_in, by_browser) {
                (Some(true), _) => None,
                (Some(false), true) => Some("Sign in with Google to use Antigravity.".to_owned()),
                (None, true) => Some(
                    "Antigravity is installed. Google account access is not checked yet."
                        .to_owned(),
                ),
                (_, false) => {
                    let label = match self.instance.auth_method.as_str() {
                        "gemini-api-key" => "Gemini API key",
                        _ => "Agent Platform",
                    };
                    Some(format!(
                        "Connect with {label} to use Antigravity and load models."
                    ))
                }
            });
        let status = match (&checked.error, signed_in) {
            (Some(_), _) => "error",
            (None, true) => "ready",
            (None, false) => "warning",
        };
        self.snapshot(&checked, known, message, status)
    }
}
