//! An instance in the provider list (`checkFxProviderStatus`): whether `fx` is
//! there, which of its backends are signed in, what they offer, and the skills
//! of a folder.

use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use async_trait::async_trait;
use futures_util::future::join_all;
use regex::Regex;
use serde_json::{Value, json};
use talia_acp_registry::command::{Broken, Ended, to_end_in};
use talia_claude::settings::var;
use talia_claude_cli::Env;
use talia_claude_cli::executable::parse_version;
use talia_kernel::{FolderCatalog, ProviderStatus};
use talia_prims::Clock;
use talia_prims::datetime::DateTimeUtc;
use talia_prims::js::trim;

use crate::models::{self, BUILT_IN_BACKENDS, Backend, Choice};
use crate::settings::Instance;
use crate::skills;

/// How long `--version` may take.
const VERSION: Duration = Duration::from_secs(10);
/// How long every other question may take.
const ANSWER: Duration = Duration::from_secs(10);
const MOST_OUTPUT: usize = 8 * 1024 * 1024;

/// The oldest fx the model manifest supports.
const RECOMMENDED: &str = ">=0.0.13";
const OLDEST: (u64, u64, u64) = (0, 0, 13);

/// `compatibilityAdvisory`: what the manifest says of this version. A version
/// that is not three plain numbers is not rated.
#[must_use]
pub fn compatibility(version: Option<&str>) -> Value {
    let numbers = version.and_then(|version| {
        let version = version.strip_prefix('v').unwrap_or(version);
        let mut parts = version.split('.').map(|part| {
            let digits = !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit());
            digits.then(|| part.parse::<u64>().unwrap_or(u64::MAX))
        });
        let found = (parts.next()??, parts.next()??, parts.next()??);
        parts.next().is_none().then_some(found)
    });
    let (status, message) = match numbers {
        None => ("unknown", None),
        Some(found) if found >= OLDEST => ("supported", None),
        Some(_) => (
            "unsupported",
            Some(format!(
                "This provider version is outside the supported range for this T3 Code release. Use {RECOMMENDED}."
            )),
        ),
    };
    json!({
        "status": status,
        "message": message,
        "recommendedVersion": null,
        "recommendedRange": RECOMMENDED,
    })
}

/// `resolveProviderProbeTimeoutMs`: the variable can only make it longer.
fn within(env: &Env, default: Duration) -> Duration {
    let set = var(env, "T3CODE_FX_PROBE_TIMEOUT_MS");
    let set = set.and_then(|text| trim(text).parse::<u64>().ok());
    let longer = set.filter(|&ms| ms <= i32::MAX as u64);
    longer.map_or(default, |ms| default.max(Duration::from_millis(ms)))
}

/// Runs `fx` to its end; `env` is what it gets, `within` how long it may take.
async fn run(
    instance: &Instance,
    args: &[&str],
    env: &Env,
    cwd: Option<&Path>,
    within: Duration,
    clock: &dyn Clock,
) -> Result<Ended, Broken> {
    let program = Path::new(&instance.binary);
    let ended = to_end_in(program, args, env, cwd, within, MOST_OUTPUT, clock).await?;
    if ended.more {
        return Err(Broken::Failed);
    }
    Ok(ended)
}

/// The output of a run that succeeded.
fn said(run: Result<Ended, Broken>) -> Option<String> {
    run.ok()
        .filter(|ended| ended.code == 0)
        .map(|ended| ended.output)
}

/// The backend and model fx starts a new session on in `cwd`, which can come
/// from fx's settings for that folder (`readFxDefaultChoice`).
pub async fn default_choice(instance: &Instance, cwd: &str, clock: &dyn Clock) -> Option<Choice> {
    let env = &instance.env;
    let limit = within(env, ANSWER);
    let args = ["status", "--json"];
    let cwd = Some(Path::new(cwd));
    let status = models::status(&said(run(instance, &args, env, cwd, limit, clock).await)?)?;
    Some(Choice {
        backend: Some(status.backend()),
        model: status.model()?.to_owned(),
    })
}

/// fx's own id rule for a configured endpoint.
static ENDPOINT: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^[A-Za-z][0-9A-Za-z_-]*$").ok());

/// Configured endpoints are the `providers` keys of fx's profile settings.
fn configured_backends(env: &Env) -> Vec<String> {
    let set = |name: &str| var(env, name).map(|value| trim(value).to_owned());
    let filled = |name: &str| set(name).filter(|value| !value.is_empty());
    let profile = filled("FX_HOME")
        .map(PathBuf::from)
        .or_else(|| filled("HOME").map(|home| Path::new(&home).join(".fx")));
    let Some(profile) = profile else {
        return Vec::new();
    };
    let text = std::fs::read(profile.join("settings.json")).unwrap_or_default();
    let settings: Value = serde_json::from_slice(&text).unwrap_or_default();
    let providers = settings.get("providers").and_then(Value::as_object);
    providers
        .into_iter()
        .flat_map(|providers| providers.keys())
        .filter(|id| {
            ENDPOINT.as_ref().is_some_and(|rule| rule.is_match(id))
                && !BUILT_IN_BACKENDS
                    .iter()
                    .any(|it| it.id == id.to_ascii_lowercase())
        })
        .cloned()
        .collect()
}

/// Older fx releases reject newer built-in backends.
fn is_unknown_backend(ended: &Ended) -> bool {
    let complaint = format!("{}\n{}", ended.output, ended.complaint).to_lowercase();
    ended.code != 0
        && (complaint.contains("unknown provider")
            || complaint.contains("unknown configured provider"))
}

struct Found {
    installed: bool,
    version: Option<String>,
    status: &'static str,
    auth: Value,
    message: Option<String>,
    default_model: Option<String>,
    backends: Vec<Backend>,
    full_access: bool,
}

impl Found {
    fn without_account(
        installed: bool,
        version: Option<String>,
        status: &'static str,
        message: &str,
    ) -> Self {
        Self {
            installed,
            version,
            status,
            auth: json!({"status": "unknown"}),
            message: Some(message.to_owned()),
            default_model: None,
            backends: Vec::new(),
            full_access: false,
        }
    }
}

pub struct Status {
    pub id: String,
    pub instance: Arc<Instance>,
    pub clock: Arc<dyn Clock>,
}

impl Status {
    /// A mise shim for a missing tool would otherwise download it.
    fn env(&self) -> Env {
        let mut env = self.instance.env.clone();
        env.insert("MISE_OFFLINE".into(), "1".into());
        env
    }

    async fn ask(&self, args: &[&str], env: &Env) -> Result<Ended, Broken> {
        let limit = within(&self.instance.env, ANSWER);
        run(&self.instance, args, env, None, limit, &*self.clock).await
    }

    /// One backend's sign-in and models. `FX_PROVIDER` points `status` and
    /// `models` at it; fx refuses a backend without a saved model unless
    /// `FX_MODEL` names one, and neither command uses it. `None` when this fx
    /// does not know the backend.
    async fn backend(&self, id: &str, name: &str, login: Option<&str>) -> Option<Backend> {
        let mut env = self.env();
        env.insert("FX_PROVIDER".into(), id.into());
        env.insert("FX_MODEL".into(), models::DEFAULT.into());
        let answer = self.ask(&["status", "--json"], &env).await;
        if answer.as_ref().is_ok_and(is_unknown_backend) {
            return None;
        }
        let status = said(answer).and_then(|text| models::status(&text));
        let auth = models::auth(status.as_ref().and_then(|it| it.auth.as_deref()));
        let signed_in = match auth["status"].as_str() {
            Some("unknown") => None,
            other => Some(other == Some("authenticated")),
        };
        let listed = if signed_in == Some(false) {
            None
        } else {
            said(self.ask(&["models", "--json"], &env).await).and_then(|text| models::listed(&text))
        };
        let sign_in_hint = match login {
            Some(login) => format!("Signed out. Run `{login}` on this machine."),
            None => status
                .as_ref()
                .and_then(models::Status::sign_in_help)
                .unwrap_or("fx has no credential for this backend.")
                .to_owned(),
        };
        Some(Backend {
            id: id.to_owned(),
            name: name.to_owned(),
            signed_in,
            sign_in_hint,
            models: listed,
        })
    }

    async fn found(&self) -> Found {
        let env = self.env();
        let limit = within(&self.instance.env, VERSION);
        let args = ["--version"];
        let version = run(&self.instance, &args, &env, None, limit, &*self.clock).await;
        let version = match version {
            Ok(answer) => answer,
            Err(broken) => {
                let missing = broken == Broken::NotFound;
                let message = if missing {
                    "fx is not installed or not on PATH."
                } else {
                    "Failed to run `fx --version`."
                };
                return Found::without_account(!missing, None, "error", message);
            }
        };
        if version.code != 0 {
            let message = "fx is installed but failed to run.";
            return Found::without_account(true, None, "error", message);
        }
        let version = parse_version(&format!("{}\n{}", version.output, version.complaint));
        let status = said(self.ask(&["status", "--json"], &env).await);
        let status = status.and_then(|text| models::status(&text));

        let configured = configured_backends(&self.instance.env);
        let built_in = BUILT_IN_BACKENDS
            .iter()
            .map(|it| self.backend(it.id, it.name, Some(it.login)));
        let endpoints = configured.iter().map(|id| self.backend(id, id, None));
        let (built_in, endpoints) = tokio::join!(join_all(built_in), join_all(endpoints));
        let backends: Vec<Backend> = built_in.into_iter().chain(endpoints).flatten().collect();

        let model = status.as_ref().and_then(models::Status::model);
        let source = status
            .as_ref()
            .map_or_else(|| "gateway".to_owned(), models::Status::backend);
        let default = backends.iter().find(|it| it.id == source);
        let default_model = model.map(|model| {
            let listed = default.and_then(|it| it.models.as_ref());
            let listed = listed.and_then(|it| it.iter().find(|listed| listed.id == model));
            listed.map_or_else(|| model.to_owned(), |it| it.name.clone())
        });
        // A ready snapshot replaces the model list, so every backend that may
        // be signed in must have listed.
        let mut listing = backends.iter().filter(|it| it.signed_in != Some(false));
        let listing_failed =
            listing.clone().next().is_none() || listing.any(|it| it.models.is_none());
        let signed_in = backends.iter().find(|it| it.signed_in == Some(true));
        let mut auth = models::auth(status.as_ref().and_then(|it| it.auth.as_deref()));
        if auth["status"] != "authenticated"
            && let Some(backend) = signed_in
        {
            auth = json!({"status": "authenticated", "label": backend.name});
        }
        let (state, message) = match auth["status"].as_str() {
            Some("unauthenticated") => ("error", Some("Run `fx login` to sign in.".to_owned())),
            Some("unknown") => (
                "warning",
                Some("fx is installed but login state could not be determined.".to_owned()),
            ),
            _ => match default.filter(|it| it.signed_in == Some(false)) {
                Some(backend) => (
                    "warning",
                    Some(format!(
                        "fx's default backend, {}, is signed out. Pick a model on another backend or sign in.",
                        backend.name
                    )),
                ),
                None if listing_failed => (
                    "warning",
                    Some(
                        "fx is installed but model listing failed. Model options may be incomplete."
                            .to_owned(),
                    ),
                ),
                None => ("ready", None),
            },
        };
        let full_access =
            status.is_some_and(|it| it.modes.iter().any(|mode| mode == models::FULL_ACCESS_MODE));
        Found {
            installed: true,
            version,
            status: state,
            auth,
            message,
            default_model,
            backends,
            full_access,
        }
    }

    fn snapshot(&self, found: Found, now: i64) -> Value {
        let offered = models::offered(
            &self.instance.custom_models,
            found.default_model.as_deref(),
            &found.backends,
        );
        let enabled = self.instance.enabled;
        let checked = DateTimeUtc::from_millis(now).map(|at| at.format_iso());
        let mut modes = vec!["approval-required", "auto"];
        if found.full_access {
            modes.push(models::FULL_ACCESS_MODE);
        }
        let mut shown = json!({
            "displayName": "fx",
            "showInteractionModeToggle": false,
            // What the instance registry says of one that only writes texts.
            "investigatesCheckout": false,
            "supportedRuntimeModes": modes,
            "enabled": enabled,
            "installed": found.installed,
            "version": found.version,
            "status": if enabled { found.status } else { "disabled" },
            "auth": found.auth,
            "setup": {"canAuthenticate": false, "canInstall": false},
            "models": offered,
            "slashCommands": [],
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
            // Every `fx acp` session is saved under `~/.fx` and cannot be
            // deleted, so one for a title would stay on disk.
            "supportsTextGeneration": false,
        });
        if let Some(message) = found.message {
            shown["message"] = json!(message);
        }
        if enabled && found.installed {
            shown["compatibilityAdvisory"] = compatibility(found.version.as_deref());
        }
        if !found.backends.is_empty() {
            // A failed listing does not stop a backend's models from running.
            let listed: Vec<Value> = found
                .backends
                .iter()
                .map(|backend| match backend.signed_in {
                    Some(false) => json!({
                        "name": backend.name,
                        "unavailableReason": backend.sign_in_hint,
                    }),
                    _ => json!({"name": backend.name}),
                })
                .collect();
            shown["subProviders"] = json!(listed);
        }
        shown
    }
}

#[async_trait]
impl ProviderStatus for Status {
    fn pending(&self, now: i64) -> Value {
        let message = if self.instance.enabled {
            "Checking fx CLI availability..."
        } else {
            "fx is disabled in T3 Code settings."
        };
        let found = Found::without_account(false, None, "warning", message);
        self.snapshot(found, now)
    }

    async fn check(&self, now: i64) -> Value {
        if !self.instance.enabled {
            return self.pending(now);
        }
        let found = self.found().await;
        self.snapshot(found, now)
    }

    async fn folder(&self, cwd: &str, machine: &Value) -> Option<FolderCatalog> {
        if !self.instance.enabled {
            return None;
        }
        let home = var(&self.instance.env, "HOME").map(str::to_owned);
        let cwd = cwd.to_owned();
        let found = tokio::task::spawn_blocking(move || skills::discover(&cwd, home.as_deref()));
        let skills = found.await.ok()?;
        Some(FolderCatalog {
            skills: Value::Array(skills),
            slash_commands: machine["slashCommands"].clone(),
            pending: false,
            models: None,
            models_pending: false,
        })
    }
}
