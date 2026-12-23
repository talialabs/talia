//! An instance in the provider list (`checkAntigravityProvider`).

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_acp::error::AcpError;
use talia_acp::runtime::Runtime;
use talia_claude_cli::Spawner;
use talia_kernel::{FolderCatalog, ProviderStatus, RunningProgram};
use talia_prims::{Clock, clock};

use crate::catalog::{Catalog, Known};
use crate::flavor::{DRIVER, needs_sign_in};
use crate::launch::Instance;
use crate::managed::{self, Runtimes};
use crate::probe::{self, Look};
use crate::skills;
use crate::text;
use crate::usage::{Account, Program, Shown};
use crate::version;
use talia_claude::ClaudeModels;
use talia_claude::provider_catalog::{self, ProviderCatalog};

/// How long `--version` may take.
const VERSION: Duration = Duration::from_secs(30);
/// How long the agent has to say what the account offers.
const PROBE: Duration = Duration::from_secs(60);
/// For models that somebody asked for again, which takes one choice of each.
const REFRESH: Duration = Duration::from_secs(90);
/// What a SOCKS proxy without the Python library for it answers.
const SOCKS: &str = "python-socks is required to use a SOCKS proxy";
/// The agent is not asked again sooner: each start unpacks a lot.
const PROBE_AGAIN_MS: i64 = 5 * 60_000;

pub struct Status {
    pub id: String,
    pub instance: Arc<Instance>,
    pub catalog: Arc<Catalog>,
    pub spawner: Arc<dyn Spawner>,
    pub clock: Arc<dyn Clock>,
    pub runtimes: Arc<Runtimes>,
    pub(crate) account: Arc<Account>,
    pub found: Mutex<Found>,
    /// Upstream's model manifest, which says which models are old.
    pub manifest: Arc<ClaudeModels>,
}

impl Drop for Status {
    /// The instance is gone or its settings changed: its reading ends.
    fn drop(&mut self) {
        self.account.stop();
    }
}

/// What earlier checks found out.
#[derive(Default)]
pub struct Found {
    /// The program of the last check, where the settings name none.
    ran: Option<RunningProgram>,
    version: Option<(PathBuf, Option<std::time::SystemTime>, String)>,
    probed_at: Option<i64>,
    /// The activations of the server's own release when the account was last
    /// looked at.
    looked_at: u64,
}

struct Checked {
    /// The `agy` to run is one on PATH that serves, so there is nothing to
    /// install.
    on_path: bool,
    installed: bool,
    version: Option<String>,
    error: Option<String>,
    /// The `agy` that answered, unless the check failed.
    program: Option<Program>,
}

/// `classifyModels`: the manifest's ids can be those of runtime 1.3, which
/// added the thinking level to the model's name. One marks the listed model it
/// belongs to.
fn classify(models: &mut [Value], catalog: Option<&ProviderCatalog>) {
    let listed: Vec<String> = models
        .iter()
        .filter_map(|model| model["slug"].as_str().map(str::to_owned))
        .collect();
    provider_catalog::classify(models, catalog, |slug| {
        if listed.iter().any(|listed| listed == slug) {
            return slug.to_owned();
        }
        // `legacyAntigravityFamily`: the longest listed name it begins with.
        let family = listed.iter().filter(|family| {
            let rest = slug.strip_prefix(family.as_str());
            rest.is_some_and(|rest| rest.starts_with('-'))
        });
        family
            .max_by_key(|family| family.len())
            .map_or_else(|| slug.to_owned(), Clone::clone)
    });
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

    /// The `agy` that sessions run, if there is one.
    async fn program(&self) -> Option<Program> {
        self.instance.probe_path(true).await;
        let program = self.instance.executable().ok()?;
        let version = self.version(&program).await;
        Some((program, version))
    }

    /// `renewed`: what is known may be out of date, so it is learnt again.
    async fn look(&self, renewed: bool) -> Result<(), AcpError> {
        let folder = self.instance.profile.join("talia-probe");
        let (instance, cwd) = (Arc::clone(&self.instance), folder.clone());
        let command = tokio::task::spawn_blocking(move || {
            let (mut command, lease) = instance.command(&cwd, &[], None)?;
            // Without a display the agent says that nobody is signed in,
            // instead of opening a browser on this machine.
            for name in ["DISPLAY", "WAYLAND_DISPLAY"] {
                command.env.remove(std::ffi::OsStr::new(name));
            }
            std::fs::create_dir_all(&cwd).map_err(|error| error.to_string())?;
            Ok::<_, String>((command, lease))
        });
        let (command, _lease) = command
            .await
            .map_err(|error| error.to_string())
            .and_then(|command| command)
            .map_err(|detail| AcpError::Spawn {
                command: "agy".to_owned(),
                detail,
            })?;
        let launch = probe::launch(&self.instance, command, &folder, true);
        let look = Look::new(Arc::clone(&self.catalog));
        let runtime = Runtime::start(&*self.spawner, launch, Arc::clone(&self.clock), look).await?;
        let opened = runtime.open(None, None).await;
        // A sign-in or a session may have told in the meantime.
        if opened.is_ok() && (renewed || self.catalog.known().signed_in.is_none()) {
            probe::learn(&runtime, &self.catalog).await;
        }
        runtime.kill();
        opened.map(drop)
    }

    /// `refreshModels`: a session of its own, whatever is known already.
    async fn look_again(&self) -> Result<(), String> {
        // No session is opened with one that would not be served.
        if let Some((program, version)) = self.program().await
            && let Some(error) = outdated(&program, version.as_deref())
        {
            return Err(error);
        }
        let look = clock::timeout(&*self.clock, REFRESH, self.look(true));
        match self.catalog.look(look).await {
            // Somebody signs in or out: the check after that looks.
            None | Some(Some(Ok(()))) => Ok(()),
            Some(None) => Err(
                "Antigravity model refresh timed out. Try again or check Google sign-in."
                    .to_owned(),
            ),
            Some(Some(Err(error))) if needs_sign_in(&error) => {
                self.catalog.signed_out();
                Err(
                    "Sign in to Antigravity in provider settings before refreshing models."
                        .to_owned(),
                )
            }
            Some(Some(Err(error))) => Err(refresh_failed(&error)),
        }
    }

    async fn checked(&self, now: i64) -> Checked {
        let failed = |installed: bool, version: Option<String>, error: String| Checked {
            on_path: false,
            installed,
            version,
            error: Some(error),
            program: None,
        };
        if let Some(issue) = self.instance.issue() {
            return failed(true, None, issue.to_owned());
        }
        self.instance.probe_path(true).await;
        let program = self.instance.executable();
        {
            let ran = program
                .as_ref()
                .ok()
                .filter(|_| self.instance.binary.is_empty());
            let ran = ran.map(|path| RunningProgram {
                path: path.clone(),
                downloaded: self.instance.is_download(path),
            });
            let mut found = self.found.lock().unwrap_or_else(PoisonError::into_inner);
            found.ran = ran;
        }
        let program = match program {
            Ok(program) => program,
            Err(error) => return failed(false, None, error),
        };
        let found = self.version(&program).await;
        let on_path = self.instance.serves_from_path(&program);
        if let Some(error) = outdated(&program, found.as_deref()) {
            return failed(true, found, error);
        }
        // A release the server has just put into use may offer other models.
        let activations = self.runtimes.activations();
        let renewed =
            self.instance.binary.is_empty() && self.catalog.known().signed_in != Some(false) && {
                let mut found = self.found.lock().unwrap_or_else(PoisonError::into_inner);
                std::mem::replace(&mut found.looked_at, activations) != activations
            };
        // After a sign-in or a sign-out it is known.
        if renewed || self.catalog.known().signed_in.is_none() {
            let due = {
                let mut found = self.found.lock().unwrap_or_else(PoisonError::into_inner);
                let due = renewed || found.probed_at.is_none_or(|at| now - at >= PROBE_AGAIN_MS);
                if due {
                    found.probed_at = Some(now);
                }
                due
            };
            if due {
                let look = clock::timeout(&*self.clock, PROBE, self.look(renewed));
                match self.catalog.look(look).await {
                    // The check after the sign-in or the sign-out may look.
                    None => {
                        let mut found = self.found.lock().unwrap_or_else(PoisonError::into_inner);
                        found.probed_at = None;
                    }
                    Some(Some(Err(error))) if needs_sign_in(&error) => {
                        if self.catalog.known().signed_in.is_none() {
                            self.catalog.signed_out();
                        }
                    }
                    Some(Some(Err(error))) => {
                        tracing::warn!(%error, "Antigravity did not open a session")
                    }
                    Some(None) => tracing::warn!("Antigravity did not open a session in time"),
                    Some(Some(Ok(()))) => {}
                }
            }
        }
        Checked {
            on_path,
            installed: true,
            program: Some((program, found.clone())),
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
        account: Shown,
    ) -> Value {
        let mut modes = vec!["approval-required", "auto-accept-edits"];
        if known.has_auto {
            modes.push("auto");
        }
        modes.push("full-access");
        let (kind, label) = (&self.instance.auth_method, self.instance.auth_label());
        let mut auth = match known.signed_in {
            Some(true) => json!({"status": "authenticated", "type": kind, "label": label}),
            Some(false) if self.instance.uses_browser() => json!({"status": "unauthenticated"}),
            Some(false) => json!({"status": "unauthenticated", "type": kind, "label": label}),
            None => json!({"status": "unknown", "type": kind}),
        };
        if let Some(email) = account.email
            && known.signed_in != Some(false)
        {
            auth["email"] = json!(email);
        }
        let offered = |list: Vec<Value>| if checked.installed { list } else { Vec::new() };
        let mut models = offered(known.models);
        classify(&mut models, self.manifest.provider_catalog(DRIVER).as_ref());
        let mut shown = json!({
            "displayName": "Antigravity",
            "supportsConversationRollback": true,
            "showInteractionModeToggle": false,
            "supportedRuntimeModes": modes,
            "enabled": self.instance.enabled,
            "installed": checked.installed,
            "version": checked.version,
            "status": status,
            "auth": auth,
            "setup": {
                "canAuthenticate": true,
                "canInstall": managed::is_supported()
                    && self.instance.binary.is_empty()
                    && !checked.on_path,
            },
            "models": models,
            "slashCommands": offered(known.commands),
            "skills": [],
            // For an `agy` that answered the check; another writes the texts otherwise.
            "supportsTextGeneration": checked.program.is_some()
                && known.signed_in != Some(false)
                && text::available(&self.instance.profile),
            "investigatesCheckout": false,
            "workspaceSnapshots": [],
            "continuation": {"groupKey": format!("{DRIVER}:instance:{}", self.id)},
        });
        if let Some(message) = message {
            shown["message"] = json!(message);
        }
        if let Some(limits) = account.limits
            && checked.installed
        {
            shown["usageLimits"] = limits;
        }
        shown
    }
}

#[async_trait]
impl ProviderStatus for Status {
    fn program(&self) -> Option<RunningProgram> {
        let found = self.found.lock().unwrap_or_else(PoisonError::into_inner);
        found.ran.clone()
    }

    fn pending(&self, _now: i64) -> Value {
        let known = self.catalog.known();
        let checked = Checked {
            on_path: false,
            installed: false,
            version: None,
            error: None,
            program: None,
        };
        let (message, status) = if self.instance.enabled {
            ("Checking Antigravity availability.", "warning")
        } else {
            ("Antigravity is disabled in T3 Code settings.", "disabled")
        };
        let message = Some(message.to_owned());
        self.snapshot(&checked, known, message, status, Shown::default())
    }

    async fn check(&self, now: i64) -> Value {
        if !self.instance.enabled {
            return self.pending(now);
        }
        let checked = self.checked(now).await;
        let known = self.catalog.known();
        let signed_in = known.signed_in == Some(true);
        let by_browser = self.instance.uses_browser();
        let label = self.instance.auth_label();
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
                (Some(false), false) => Some(format!(
                    "Connect with {label} to use Antigravity and load models."
                )),
                (None, false) => Some(format!(
                    "Antigravity is installed. Connect with {label} to load models."
                )),
            });
        let status = match (&checked.error, signed_in) {
            (Some(_), _) => "error",
            (None, true) => "ready",
            (None, false) => "warning",
        };
        let account = self.account.check(checked.program.clone());
        self.snapshot(&checked, known, message, status, account)
    }

    async fn limits(&self, _now: i64) -> Option<Value> {
        // A key or an Agent Platform has no quota to ask about again.
        if !self.instance.enabled || !self.instance.uses_browser() {
            return None;
        }
        if !self.instance.may_read_usage() {
            return Some(self.account.refresh(None).await);
        }
        let program = self.program().await;
        Some(self.account.refresh(program).await)
    }

    /// Nobody waits for this one: it starts a reading if one is due, and the
    /// list is told when that ends.
    async fn recent_limits(&self, now: i64) -> Option<Value> {
        if !self.instance.enabled || !self.instance.uses_browser() {
            return None;
        }
        if !self.instance.may_read_usage() {
            return self.limits(now).await;
        }
        let program = self.program().await;
        self.account.check(program);
        None
    }

    async fn refresh_models(&self) -> Option<Result<(), String>> {
        if !self.instance.enabled {
            return None;
        }
        Some(self.look_again().await)
    }

    fn restate(&self, shown: &mut Value) {
        if self.instance.enabled {
            self.account.restate(shown);
        }
    }

    async fn folder(&self, cwd: &str, machine: &Value) -> Option<FolderCatalog> {
        if !self.instance.enabled {
            return None;
        }
        let commands = machine["slashCommands"].clone();
        // Only what the last check read of the `agy` in use counts.
        let version = {
            let found = self.found.lock().unwrap_or_else(PoisonError::into_inner);
            let version = found.version.as_ref();
            version.and_then(|(.., version)| version::parse(version))
        };
        let expands_home = version::is_at_least(version, version::SKILLS_CONFIG_HOME);
        let (instance, cwd) = (Arc::clone(&self.instance), PathBuf::from(cwd));
        let found = tokio::task::spawn_blocking(move || {
            skills::discover(&skills::Places {
                cwd: &cwd,
                home: &instance.home,
                profile: &instance.profile,
                expands_home,
            })
        });
        let mut skills = match found.await {
            Ok(Ok(skills)) => skills,
            Ok(Err(error)) => {
                tracing::warn!(%error, "could not read Antigravity workspace skills");
                return None;
            }
            Err(error) => {
                tracing::warn!(%error, "could not read Antigravity workspace skills");
                return None;
            }
        };
        // `agy` uses only some of the skills it brings, and lists those.
        let offered = |name: &Value| {
            let listed = commands.as_array().into_iter().flatten();
            listed.into_iter().any(|command| command["name"] == *name)
        };
        skills.retain(|skill| skill["scope"] != skills::BUILT_IN || offered(&skill["name"]));
        let pending = commands.as_array().is_none_or(Vec::is_empty);
        Some(FolderCatalog {
            skills: Value::Array(skills),
            slash_commands: if commands.is_array() {
                commands
            } else {
                json!([])
            },
            pending,
            models: None,
            models_pending: false,
        })
    }
}

/// Why the `agy` of this version is of no use, when it is too old.
fn outdated(program: &Path, version: Option<&str>) -> Option<String> {
    let version = version?;
    if version::is_at_least(version::parse(version), version::OPEN_MODEL_ACCESS) {
        return None;
    }
    Some(format!(
        "Antigravity {version} only serves allowlisted editors, not T3 Code. Update the Antigravity executable at {} to 1.5.1 or newer, then retry.",
        program.display()
    ))
}

fn refresh_failed(error: &AcpError) -> String {
    const FAILED: &str =
        "Could not refresh Antigravity models. The previous model list is unchanged.";
    match error {
        // It did not start: why says more than that the refresh failed.
        AcpError::Spawn { detail, .. } => detail.clone(),
        AcpError::Request {
            data: Some(data), ..
        } if data["details"]
            .as_str()
            .is_some_and(|details| details.contains(SOCKS)) =>
        {
            format!("{FAILED} Antigravity reported: {SOCKS}")
        }
        _ => FAILED.to_owned(),
    }
}
