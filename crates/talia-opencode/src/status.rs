//! What the provider list says about an instance (`status.ts`,
//! `versionProbe.ts`, and the limits and the folder's catalog of `driver.ts`).

use std::sync::{Arc, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};
use talia_kernel::{FolderCatalog, ProviderStatus};
use talia_prims::datetime::DateTimeUtc;
use talia_prims::{js, timeout};
use talia_provider::ProviderAdapter as _;
use tokio::sync::oneshot;

use crate::adapter::{Held, Instance, OpenCodeAdapter};
use crate::client::Client;
use crate::server::{probe_timeout, verify};
use crate::{catalog, go, process, v2, version};

/// `OPENCODE_VERSION_PROBE_TIMEOUT_MS`
const CLI_TIMEOUT: Duration = Duration::from_secs(10);
/// `OPENCODE_SERVER_PROBE_TIMEOUT_MS`
const SERVER_TIMEOUT: Duration = Duration::from_secs(5);
const COMMANDS_TIMEOUT: Duration = Duration::from_secs(10);
const MODELS_TIMEOUT: Duration = Duration::from_secs(10);

struct Found {
    installed: bool,
    version: Option<String>,
    status: &'static str,
    auth: Value,
    message: Option<String>,
    models: Vec<Value>,
    skills: Vec<Value>,
    commands: Vec<Value>,
    /// Not even a version was learned.
    unprobed: bool,
    /// An OpenCode 2 answered, which offers plan mode and runtime modes.
    second: bool,
}

impl Found {
    fn without_inventory(installed: bool, status: &'static str, message: String) -> Self {
        Self {
            installed,
            version: None,
            status,
            auth: json!({ "status": "unknown" }),
            message: Some(message),
            models: Vec::new(),
            skills: Vec::new(),
            commands: Vec::new(),
            unprobed: false,
            second: false,
        }
    }
}

/// What the server lists.
struct Inventory {
    providers: Value,
    agents: Value,
    skills: Value,
    commands: Value,
}

/// `loadOpenCodeInventory`: only the providers have to answer.
async fn inventory(client: &Client) -> Result<Inventory, String> {
    let (providers, agents, skills, commands) = tokio::join!(
        client.get("/provider"),
        client.get("/agent"),
        client.get("/skill"),
        client.get("/command"),
    );
    let providers = providers.map_err(|error| error.message)?;
    if providers.is_null() {
        return Err("OpenCode provider list was empty.".to_owned());
    }
    Ok(Inventory {
        providers,
        agents: agents.unwrap_or_default(),
        skills: skills.unwrap_or_default(),
        commands: commands.unwrap_or_default(),
    })
}

/// `formatOpenCodeProbeError`.
fn failure(detail: &str, external: bool, phase: &str, url: &str) -> (bool, bool, String) {
    let detail = js::trim(detail);
    let lower = js::to_lower_case(detail);
    let has = |needles: &[&str]| needles.iter().any(|needle| lower.contains(needle));
    let installed = |message: &str| (true, false, message.to_owned());
    if external {
        regex!(
            REFUSED,
            r"(?:^|\s)(?:status(?:\s+code)?(?:\s*[:=]\s*|\s+)|http(?:/[0-9](?:\.[0-9])?)?\s+)(?:401|403)\b"
        );
        regex!(WORDS, r"\b(?:unauthorized|forbidden)\b");
        if REFUSED.is_match(&lower) || WORDS.is_match(&lower) {
            let message =
                "OpenCode server rejected authentication. Check the server URL and password.";
            return (true, true, message.to_owned());
        }
        if has(&[
            "econnrefused",
            "enotfound",
            "fetch failed",
            "networkerror",
            "timed out",
            "timeout",
            "socket hang up",
        ]) {
            return installed(&format!(
                "Couldn't reach the configured OpenCode server at {url}. Check that the server is running and the URL is correct."
            ));
        }
        return installed(match detail {
            "" => "Failed to connect to the configured OpenCode server.",
            detail => detail,
        });
    }
    if has(&["enoent", "notfound"]) {
        let message = "OpenCode CLI (`opencode`) is not installed or not on PATH.";
        return (false, false, message.to_owned());
    }
    if has(&["quarantine"]) {
        return installed(
            "macOS is blocking the OpenCode binary (quarantine). Run `xattr -d com.apple.quarantine $(which opencode)` to fix this.",
        );
    }
    if has(&["invalid code signature", "corrupted"]) {
        return installed(
            "macOS killed the OpenCode process due to an invalid code signature. The binary may be corrupted. Try reinstalling OpenCode.",
        );
    }
    let label = if phase == "inventory" {
        "Failed to load OpenCode provider inventory"
    } else {
        "Failed to execute OpenCode CLI health check"
    };
    installed(&match detail {
        "" => format!("{label}."),
        detail => format!("{label}: {detail}"),
    })
}

/// Whether the configured server runs on this machine.
fn is_local(url: &str) -> bool {
    let Ok(url) = url::Url::parse(js::trim(url)) else {
        return false;
    };
    let local = match url.host() {
        Some(url::Host::Domain(host)) => host == "localhost",
        Some(url::Host::Ipv4(address)) => address.octets()[0] == 127,
        Some(url::Host::Ipv6(address)) => address.is_loopback(),
        None => false,
    };
    matches!(url.scheme(), "http" | "https") && local
}

impl Instance {
    fn environment_for_probe(&self) -> process::Env {
        let mut env = self.env.clone();
        env.insert("MISE_OFFLINE".into(), "1".into());
        env
    }

    /// `probeOpenCodeBinary`: what `opencode --version` says.
    pub(crate) async fn cli_version(&self) -> Result<String, String> {
        let env = self.environment_for_probe();
        let limit = probe_timeout(CLI_TIMEOUT, &env);
        let run = process::run(&self.settings.binary_path, &["--version"], &env);
        let output = timeout(&*self.host.env.clock, limit, run).await;
        let output = output.ok_or_else(|| {
            format!(
                "OpenCode CLI version probe timed out after {} seconds.",
                limit.as_secs_f64()
            )
        })??;
        version::parse(&output).ok_or_else(|| {
            "Unable to determine OpenCode version from `opencode --version` output.".to_owned()
        })
    }

    /// `probeOpenCodeServer`: the version of the configured server.
    async fn server_version(&self) -> Result<String, String> {
        let settings = &self.settings;
        let base = url::Url::parse(&settings.server_url)
            .ok()
            .filter(|url| matches!(url.scheme(), "http" | "https"))
            .ok_or("The OpenCode server URL is not a valid http:// or https:// URL.")?;
        let limit = probe_timeout(SERVER_TIMEOUT, &self.environment_for_probe());
        for path in ["/api/info", "/global/health"] {
            let mut url = base.clone();
            url.set_path(&format!("{}{path}", base.path().trim_end_matches('/')));
            let mut request = hyper::Request::builder().uri(url.as_str());
            if !settings.server_password.is_empty() {
                let pair = format!("opencode:{}", settings.server_password);
                let value = format!("Basic {}", STANDARD.encode(pair));
                request = request.header(hyper::header::AUTHORIZATION, value);
            }
            let request = request
                .body(Default::default())
                .map_err(|_| "Couldn't reach the OpenCode server.")?;
            let answer = self.http.fetch(request);
            let (status, content_type, body) = timeout(&*self.host.env.clock, limit, answer)
                .await
                .ok_or("Timed out while checking the OpenCode server version.")?
                .ok_or("Couldn't reach the OpenCode server.")?;
            if status == 401 {
                let message = "401 Unauthorized: the OpenCode server rejected the password.";
                return Err(message.to_owned());
            }
            if status != 200 || !content_type.starts_with("application/json") {
                continue;
            }
            let body: Value = serde_json::from_slice(&body).unwrap_or_default();
            let identified = if path == "/api/info" {
                body["pid"].is_i64()
            } else {
                body["healthy"] == true
            };
            if identified && let Some(version) = body["version"].as_str().and_then(version::parse) {
                return Ok(version);
            }
        }
        Err("The server did not identify itself as OpenCode.".to_owned())
    }

    pub(crate) fn external(&self) -> bool {
        !self.settings.server_url.is_empty()
    }

    pub(crate) fn external_client(&self, folder: &str) -> Client {
        let settings = &self.settings;
        Client::new(
            self.http.clone(),
            &settings.server_url,
            &settings.server_password,
            folder,
        )
    }

    /// Asks which version this is, when no check has yet.
    pub(crate) async fn probe(&self) {
        let probed = if self.external() {
            self.server_version().await
        } else {
            self.cli_version().await
        };
        if let Ok(probed) = probed {
            *self.probed.lock().unwrap_or_else(PoisonError::into_inner) = Some(probed);
        }
    }

    /// What the check finds, without the models the user added. `probe_ended`
    /// is told whether the version stayed unknown, as soon as that is settled.
    async fn find(self: &Arc<Self>, probe_ended: oneshot::Sender<bool>) -> Found {
        let external = self.external();
        let url = &self.settings.server_url;
        let failed = |detail: &str, found_version: Option<String>, phase: &str| {
            let (installed, signed_out, message) = failure(detail, external, phase, url);
            let mut found = Found::without_inventory(installed, "error", message);
            found.version = found_version;
            if signed_out {
                found.auth = json!({ "status": "unauthenticated" });
            }
            found
        };
        let probed = if external {
            self.server_version().await
        } else {
            self.cli_version().await
        };
        let probed = match probed {
            Ok(probed) => probed,
            Err(detail) => {
                let mut found = failed(&detail, None, "version");
                found.unprobed = true;
                let _ = probe_ended.send(true);
                return found;
            }
        };
        let _ = probe_ended.send(false);
        *self.probed.lock().unwrap_or_else(PoisonError::into_inner) = Some(probed.clone());
        if version::is_second_generation(&probed) {
            return self.find_second(probed).await;
        }
        let refused = |detected: &str| {
            let message = if version::is_second_generation(detected) {
                // Only a server that answers as another than the one probed.
                Some("The server did not identify itself as OpenCode.".to_owned())
            } else {
                version::refusal(Some(detected))
            };
            message.map(|message| {
                let mut found = Found::without_inventory(true, "error", message);
                found.version = Some(detected.to_owned());
                found
            })
        };
        if let Some(found) = refused(&probed) {
            return found;
        }
        let folder = self.host.cwd.display().to_string();
        let mut answered = probed.clone();
        let loaded = if external {
            let client = self.external_client(&folder);
            match verify(&client, &self.env, &*self.host.env.clock).await {
                Ok(found) => {
                    answered = found;
                    inventory(&client).await
                }
                Err(detail) => Err(detail),
            }
        } else {
            match self.owner.borrow(&folder).await {
                Ok(lease) => {
                    let server = &lease.server;
                    answered.clone_from(&server.version);
                    let client = Client::new(
                        self.http.clone(),
                        &server.serving.url,
                        &server.password,
                        &folder,
                    );
                    inventory(&client).await
                }
                Err(detail) => Err(detail),
            }
        };
        // The server that answered can differ from the program the probe ran.
        if answered != probed
            && let Some(found) = refused(&answered)
        {
            return found;
        }
        let listed = match loaded {
            Ok(listed) => listed,
            Err(detail) => return failed(&detail, Some(answered), "inventory"),
        };
        let models = catalog::models(&listed.providers, &listed.agents);
        let connected = listed.providers["connected"].as_array().map_or(0, Vec::len);
        let ready = connected > 0 && !models.is_empty();
        let through = if external {
            "the configured OpenCode server"
        } else {
            "OpenCode"
        };
        let message = if connected > 0 && !ready {
            "OpenCode upstream providers are connected, but it did not list any models yet."
                .to_owned()
        } else if connected > 0 {
            let plural = if connected == 1 { "" } else { "s" };
            format!("{connected} upstream provider{plural} connected through {through}.")
        } else if external {
            "Connected to the configured OpenCode server, but it did not report any connected upstream providers.".to_owned()
        } else {
            "OpenCode is available, but it did not report any connected upstream providers."
                .to_owned()
        };
        Found {
            installed: true,
            version: Some(answered),
            status: if ready { "ready" } else { "warning" },
            auth: json!({
                "status": if ready { "authenticated" } else { "unknown" },
                "type": "opencode",
            }),
            message: Some(message),
            models,
            skills: catalog::skills(&listed.skills),
            commands: catalog::commands(&listed.commands),
            unprobed: false,
            second: false,
        }
    }

    async fn find_second(self: &Arc<Self>, version: String) -> Found {
        // A configured server may have been updated since it was asked.
        self.v2.forget().await;
        let checked = v2::status::check(self, &version).await;
        let auth = if checked.signed_in {
            "authenticated"
        } else {
            "unknown"
        };
        Found {
            installed: true,
            version: Some(version),
            status: checked.status,
            auth: json!({ "status": auth }),
            message: Some(checked.message),
            models: checked.models,
            skills: Vec::new(),
            commands: catalog::commands(&Value::Null),
            unprobed: false,
            second: true,
        }
    }

    /// The version installed here, which a server elsewhere says nothing of.
    async fn installed_version(&self, checked: &Found) -> Option<String> {
        if !self.external() {
            // Only of a check that got as far as asking for the inventory, and
            // upstream says none of an OpenCode 2 it runs itself.
            return checked.version.clone().filter(|_| !checked.second);
        }
        if !is_local(&self.settings.server_url) {
            return None;
        }
        self.cli_version().await.ok()
    }
}

/// A list that failed or still loads has to recover by itself; a ready one is
/// not worth starting a server for.
fn checks_on_interval(shown: &Value) -> bool {
    shown["enabled"] == true
        && shown["installed"] == true
        && shown["status"] != "ready"
        && shown["auth"]["status"] == "unknown"
}

/// `usageLimits` where no key of OpenCode Go is read.
fn usage_limits(now: i64, allowed: bool, unprobed: bool) -> Value {
    let checked_at = iso(now);
    let mut limits = json!({ "checkedAt": checked_at, "windows": [] });
    if unprobed {
        limits["unavailable"] = json!({
            "reason": "probeFailed",
            "message": "OpenCode could not read workspace usage.",
        });
    } else if allowed {
        limits["unavailable"] = json!({ "reason": "unsupported" });
    } else {
        limits["needsUsageAccess"] = true.into();
    }
    limits
}

fn iso(now: i64) -> String {
    DateTimeUtc::from_millis(now)
        .map(DateTimeUtc::format_iso)
        .unwrap_or_default()
}

pub(crate) struct Status(
    pub Arc<Instance>,
    /// Dropped with the status, see [`Held`].
    #[expect(dead_code, reason = "held, never read")]
    pub Arc<Held>,
);

impl Status {
    /// `usageLimits` of a check: what an OpenCode 2 tells of its Console
    /// workspace, else what the key of OpenCode Go does.
    async fn usage(&self, now: i64, unprobed: bool) -> Value {
        let go = self.go_usage(now, unprobed);
        if !unprobed && self.0.settings.enabled && v2::text::speaks_it(&self.0).await {
            return v2::usage::limits_of(&self.0, &iso(now), go).await;
        }
        go.await
    }

    /// OpenCode Go's key is read only once the user allows it, and a server of
    /// somebody else keeps its credentials to itself.
    async fn go_usage(&self, now: i64, unprobed: bool) -> Value {
        let instance = &self.0;
        let settings = &instance.settings;
        if unprobed || !settings.usage_allowed || !settings.enabled || instance.external() {
            return usage_limits(now, settings.usage_allowed, unprobed);
        }
        let clock = &*instance.host.env.clock;
        let (env, home) = (&instance.env, &instance.host.home);
        go::limits(&instance.http, go::USAGE_URL, env, home, clock, &iso(now)).await
    }

    fn snapshot(&self, mut found: Found) -> Value {
        let instance = &self.0;
        let settings = &instance.settings;
        let adapter = OpenCodeAdapter(Arc::clone(instance));
        let mut out = json!({
            "displayName": "OpenCode",
            "continuation": { "groupKey": adapter.continuation_key() },
            "showInteractionModeToggle": false,
            "investigatesCheckout": false,
            "setup": { "canAuthenticate": false, "canInstall": false },
            "enabled": settings.enabled,
            "installed": found.installed,
            "version": found.version,
            "status": if settings.enabled { found.status } else { "disabled" },
            "auth": found.auth,
            "models": catalog::with_custom(std::mem::take(&mut found.models), &settings.custom_models),
            "slashCommands": found.commands,
            "skills": found.skills,
        });
        if let Some(message) = found.message {
            out["message"] = message.into();
        }
        if found.second {
            out["showInteractionModeToggle"] = true.into();
            // OpenCode has no reviewer: Auto asks like Supervised.
            out["supportedRuntimeModes"] = json!([
                "approval-required",
                "auto-accept-edits",
                "auto",
                "full-access"
            ]);
        }
        out
    }
}

#[async_trait]
impl ProviderStatus for Status {
    fn pending(&self, now: i64) -> Value {
        let settings = &self.0.settings;
        let message = if settings.enabled {
            "OpenCode provider status has not been checked in this session yet."
        } else if self.0.external() {
            "OpenCode is disabled in T3 Code settings. A server URL is configured."
        } else {
            "OpenCode is disabled in T3 Code settings."
        };
        let found = Found::without_inventory(false, "warning", message.to_owned());
        let mut snapshot = self.snapshot(found);
        if !settings.enabled {
            snapshot["usageLimits"] = usage_limits(now, settings.usage_allowed, false);
        }
        snapshot
    }

    /// `withOpenCode2Catalog`: models listed after the check report the same
    /// health the check would have.
    fn restate(&self, shown: &mut Value) {
        let Some(listed) = self.0.watch.latest() else {
            return;
        };
        let Some(version) = shown["version"].as_str().map(str::to_owned) else {
            return;
        };
        if shown["status"] == "error" || shown["status"] == "disabled" {
            return;
        }
        shown["status"] = "ready".into();
        shown["auth"]["status"] = "authenticated".into();
        shown["message"] = v2::status::ready(&version, listed.len()).into();
        let custom = &self.0.settings.custom_models;
        let models = v2::catalog::provider_models(&listed);
        shown["models"] = Value::Array(catalog::with_custom(models, custom));
    }

    async fn check(&self, now: i64) -> Value {
        if !self.0.settings.enabled {
            return self.pending(now);
        }
        // The limits are read beside the inventory once the version is known,
        // so that neither waits for the other.
        let (probe_ended, probe) = oneshot::channel();
        let limits = async {
            let unprobed = probe.await.unwrap_or(true);
            // As of when they are read: a sign-in may have changed since `now`.
            let started = self.0.host.env.now().epoch_millis();
            self.usage(started, unprobed).await
        };
        let (found, usage) = tokio::join!(self.0.find(probe_ended), limits);
        let installed_version = self.0.installed_version(&found).await;
        let version = found.version.clone();
        let mut snapshot = self.snapshot(found);
        snapshot["usageLimits"] = usage;
        if let Some(installed_version) = &installed_version {
            snapshot["installedVersion"] = installed_version.as_str().into();
        }
        snapshot["versionAdvisory"] = json!({
            "status": "unknown",
            "currentVersion": installed_version.or(version),
            "latestVersion": null,
            "updateCommand": null,
            "canUpdate": false,
            "canInstallVersion": false,
            "checkedAt": iso(now),
            "message": null,
        });
        snapshot
    }

    async fn limits(&self, now: i64) -> Option<Value> {
        Some(self.usage(now, false).await)
    }

    /// `afterUpdate` of `driver.ts`: only a configured server may be the
    /// user's background service, which then still runs the old release.
    async fn after_update(&self) {
        let instance = &self.0;
        if !instance.external() {
            return;
        }
        let replaced = v2::service::replace_outdated(instance).await;
        instance.v2.forget().await;
        // The check that follows reports what runs.
        if let Err(cause) = replaced {
            tracing::error!(
                instance = instance.id.as_str(),
                %cause,
                "Failed to replace the OpenCode service after an update."
            );
        }
    }

    fn workspace_usage(&self, whole: &Value) -> Option<Value> {
        self.0.workspaces.beside(whole)
    }

    fn checks_on_interval(&self, shown: &Value) -> bool {
        checks_on_interval(shown)
    }

    fn rereads_limits(&self) -> bool {
        // No server of OpenCode 2 is started only to read the limits again.
        let instance = &self.0;
        let asked = instance.is_second() && !v2::usage::is_unknown(instance);
        !asked || instance.v2.is_running()
    }

    async fn folder(&self, cwd: &str, machine: &Value) -> Option<FolderCatalog> {
        let instance = &self.0;
        if !instance.settings.enabled {
            return None;
        }
        if instance.is_second() {
            return v2::status::folder(instance, cwd, machine).await;
        }
        let lease;
        let client = if instance.external() {
            instance.external_client(cwd)
        } else {
            lease = instance
                .owner
                .borrow(&instance.host.cwd.display().to_string())
                .await
                .ok()?;
            Client::new(
                instance.http.clone(),
                &lease.server.serving.url,
                &lease.server.password,
                cwd,
            )
        };
        let limit = probe_timeout(COMMANDS_TIMEOUT, &instance.env);
        let clock = &*instance.host.env.clock;
        // A project's opencode.jsonc can define providers of its own.
        let listed = async { tokio::try_join!(client.get("/provider"), client.get("/agent")) };
        let (skills, commands, listed) = tokio::join!(
            client.get("/skill"),
            timeout(clock, limit, client.get("/command")),
            timeout(clock, MODELS_TIMEOUT, listed),
        );
        let pending = commands.is_none();
        let commands = commands.and_then(Result::ok).unwrap_or_default();
        let models = listed
            .and_then(Result::ok)
            .map(|(providers, agents)| catalog::models(&providers, &agents))
            .filter(|models| !models.is_empty())
            .map(|models| {
                let custom = &instance.settings.custom_models;
                Value::Array(catalog::with_custom(models, custom))
            });
        let models_pending = models.is_none();
        Some(FolderCatalog {
            skills: Value::Array(catalog::skills(&skills.unwrap_or_default())),
            slash_commands: Value::Array(catalog::commands(&commands)),
            pending,
            models: models.filter(|models| *models != machine["models"]),
            models_pending,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_refusal_of_the_password_is_told_apart_from_a_port() {
        let (_, signed_out, _) = failure("status=401 body={}", true, "version", "u");
        assert!(signed_out);
        let (_, signed_out, message) = failure("http://h:4010/x broke", true, "version", "u");
        assert!(!signed_out);
        assert_eq!(message, "http://h:4010/x broke");
    }

    #[test]
    fn the_periodic_check_is_wanted_where_upstream_wants_it() {
        let recorded: Value =
            serde_json::from_str(include_str!("../tests/fixtures/interval.json")).unwrap();
        for case in recorded.as_array().unwrap() {
            let entry = &case["entry"];
            assert_eq!(checks_on_interval(entry), case["checks"] == true, "{entry}");
        }
    }
}
