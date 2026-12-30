//! What the provider list says about an instance: the main path of
//! `CodexProvider.ts`. A check starts an app-server of its own and asks it for
//! the account, its limits, the models and the skills. Whether there is a newer
//! version is not looked up.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock, PoisonError, RwLock};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_claude::provider_catalog;
use talia_codex_client::{Client, Error, Handler, RequestError};
use talia_kernel::{FolderCatalog, ProviderStatus, RunningProgram};
use talia_model::ProviderInstanceId;
use talia_prims::clock::timeout;
use talia_prims::js;
use tokio::sync::mpsc;
use tokio::task::JoinSet;

use crate::adapter::DRIVER;
use crate::helper::Helper;
use crate::host::Host;
use crate::login::{self, Logins, Watch};
use crate::session::initialize_params;
use crate::settings::{Instance, NOT_YET};
use crate::{catalog, exec, limits, routes};

mod managed;

/// `PREFERRED_DEFAULT_CODEX_MODELS`
const PREFERRED: [&str; 4] = [
    "gpt-6.3-astra",
    "gpt-6-astra",
    "gpt-5.6-sol",
    "gpt-5.6-terra",
];
/// `CODEX_AUTH_PROBE_TIMEOUT_MS`
const LIMIT: Duration = Duration::from_secs(20);
/// What is optional has to be there before the account is given up too.
const MARGIN: Duration = Duration::from_millis(250);
/// `CODEX_CONFIG_PROBE_TIMEOUT_MS`
const CONFIG_LIMIT: Duration = Duration::from_secs(3);
/// `CODEX_CATALOG_REFRESH_TIMEOUT_MS`
const CATALOG_LIMIT: Duration = Duration::from_secs(3);
/// `DEFAULT_TIMEOUT_MS` of a probe.
const VERSION_LIMIT: Duration = Duration::from_secs(4);
const CATALOG_POLL: Duration = Duration::from_millis(100);
/// `CODEX_STARTUP_WORK_GRACE`
const STARTUP_GRACE: Duration = Duration::from_secs(60);
const STARTUP_POLL: Duration = Duration::from_millis(500);

/// What the last check of an instance found and others read: its adapter for
/// the defaults of the models, and whoever writes short texts.
#[derive(Clone, Default)]
pub(crate) struct Catalog {
    pub models: Arc<Vec<Value>>,
    pub version: Option<String>,
}

pub(crate) type Models = Arc<RwLock<Catalog>>;

pub(crate) struct Status {
    pub id: ProviderInstanceId,
    pub host: Host,
    pub instance: Instance,
    pub models: Models,
    /// The program of the last check, of an account whose login the server
    /// keeps: the settings name none.
    pub ran: RwLock<Option<RunningProgram>>,
    /// Answers for the skills of folders.
    pub helper: Arc<Helper>,
    pub logins: Logins,
    /// Of `auth.json` in the home, once somebody has asked to be told.
    pub watch: OnceLock<Watch>,
    /// The app-servers of checks that are left to finish their own work. They
    /// end with the provider.
    pub lingering: Mutex<JoinSet<()>>,
}

/// Killed if nobody gets to close it.
struct Lingering(Client);

impl Drop for Lingering {
    fn drop(&mut self) {
        self.0.control().kill();
    }
}

struct Found {
    installed: bool,
    version: Option<String>,
    status: &'static str,
    auth: Value,
    message: Option<String>,
    models: Vec<Value>,
    skills: Vec<Value>,
    modes: Option<Vec<&'static str>>,
    /// `usageLimits`
    usage: Option<Value>,
    /// What the configuration says about the models' defaults.
    config: Option<Value>,
    /// The programs of Cyber Access cannot be used.
    without_cyber: bool,
}

impl Found {
    fn without_account(installed: bool, status: &'static str, message: String) -> Self {
        Self {
            installed,
            version: None,
            status,
            auth: json!({ "status": "unknown" }),
            message: Some(message),
            models: Vec::new(),
            skills: Vec::new(),
            modes: None,
            usage: None,
            config: None,
            without_cyber: false,
        }
    }
}

/// The probe's app-server says nothing of interest unasked.
struct Deaf;

#[async_trait]
impl Handler for Deaf {
    async fn notification(&self, _method: &str, _params: Value) {}

    async fn request(&self, method: &str, _params: Value) -> Result<Value, Error> {
        Err(RequestError::method_not_found(method).into())
    }

    async fn terminated(&self, _error: &Error) {}
}

#[async_trait]
impl ProviderStatus for Status {
    /// `codex login` and `codex logout` in a terminal. A login that the server
    /// keeps is not in the home, and `talia-sign-ins` tells of its changes.
    fn outside_changes(&self) -> Option<mpsc::Receiver<()>> {
        let settings = &self.instance.settings;
        if !settings.enabled || settings.managed || self.watch.get().is_some() {
            return None;
        }
        let home = &self.instance.home;
        let home = home.effective().unwrap_or(&home.shared).to_owned();
        // A home that is made of links is watched once it is one. The check
        // says why it could not be made.
        let instance = self.instance.clone();
        let first = async move {
            let _ = instance.prepare().await;
        };
        let clock = Arc::clone(&self.host.env.clock);
        let (watch, changes) = login::watch(
            home,
            first,
            clock,
            self.logins.clone(),
            Arc::clone(&self.helper),
        );
        self.watch.set(watch).ok().map(|()| changes)
    }

    fn program(&self) -> Option<RunningProgram> {
        let ran = self.ran.read().unwrap_or_else(PoisonError::into_inner);
        ran.clone()
    }

    fn pending(&self, _now: i64) -> Value {
        let message = "Codex provider status has not been checked in this session yet.";
        let mut snapshot =
            self.snapshot(Found::without_account(false, "warning", message.to_owned()));
        if self.runs_managed() {
            snapshot["auth"]["subscriptionSharing"] = true.into();
        }
        snapshot
    }

    async fn check(&self, now: i64) -> Value {
        self.checked(now, false).await
    }

    async fn check_deferring(&self, now: i64) -> Value {
        self.checked(now, true).await
    }

    fn checks_on_interval(&self, shown: &Value) -> bool {
        // Upstream gives a managed Codex no rule of its own.
        self.instance.settings.managed || checks_on_interval(shown)
    }

    async fn limits(&self, now: i64) -> Option<Value> {
        // Those of a login that the server keeps are only on OpenAI's page.
        if !self.instance.settings.enabled || self.instance.settings.managed {
            return None;
        }
        let checked_at = iso(now);
        let failed = |message: &str| {
            Some(limits::unavailable(
                &checked_at,
                "probeFailed",
                Some(message),
            ))
        };
        // As with any other failure there are limits, only not read this time.
        if let Err(error) = self.instance.prepare().await {
            return failed(&error.to_string());
        }
        let (client, _) = match self.open(&self.instance).await {
            Ok(opened) => opened,
            Err(error) => return failed(&limits::failure(&error)),
        };
        let clock = &self.host.env.clock;
        let asked = timeout(&**clock, LIMIT, self.ask_limits(&client, &checked_at)).await;
        client.close().await;
        match asked {
            None => failed(limits::NO_ANSWER),
            Some(Err(error)) => failed(&limits::failure(&error)),
            Some(Ok(limits)) => limits,
        }
    }

    async fn folder(&self, cwd: &str, machine: &Value) -> Option<FolderCatalog> {
        if !self.instance.settings.enabled {
            return None;
        }
        let ready = self.host.ready(&self.id, &self.instance).await.ok()?;
        ready.instance.prepare().await.ok()?;
        let launch = ready.instance.app_server(own_folder(), String::new());
        let open = || async { Ok(self.open(&ready.instance).await?.0) };
        let params = json!({ "cwds": [cwd], "forceReload": true });
        let helper = &self.helper;
        let asked = helper.ask(&ready, &launch, open, "skills/list", &params);
        let answer = timeout(&*self.host.env.clock, LIMIT, asked).await;
        let answer = answer?.inspect_err(|error| {
            tracing::warn!(%error, "Codex did not say which skills a folder has");
        });
        Some(FolderCatalog {
            skills: json!(skills(&answer.ok()?, cwd)),
            slash_commands: machine["slashCommands"].clone(),
            pending: false,
            models: None,
            models_pending: false,
        })
    }
}

/// Upstream's `shouldRefreshCodexProviderOnInterval`: what a restart of Codex
/// would not change is left until the user asks.
fn checks_on_interval(shown: &Value) -> bool {
    shown["auth"]["status"] != "unauthenticated"
        && (shown["status"] != "ready"
            || shown["usageLimits"]["unavailable"]["reason"] == "probeFailed")
}

fn iso(now: i64) -> String {
    let at = talia_prims::datetime::DateTimeUtc::from_millis(now);
    at.map(|at| at.format_iso()).unwrap_or_default()
}

impl Status {
    /// `defer`: see [`ProviderStatus::check_deferring`].
    async fn checked(&self, now: i64, defer: bool) -> Value {
        if !self.instance.settings.enabled {
            return self.pending(now);
        }
        let is_managed = self.instance.settings.managed;
        let checked = self.logins.current();
        let mut snapshot = match self.host.managed.as_ref().filter(|_| is_managed) {
            Some(managed) => self.check_managed(managed, now).await,
            None => self.snapshot(self.probe(&iso(now)).await),
        };
        self.logins.confirm(&checked, &snapshot["auth"]);
        let listed = snapshot["models"].as_array().cloned().unwrap_or_default();
        // A failure that is not shown leaves what the adapter reads alone.
        if !(defer
            && snapshot["status"] == "error"
            && snapshot["auth"]["status"] != "unauthenticated")
        {
            *self.models.write().unwrap_or_else(PoisonError::into_inner) = Catalog {
                models: Arc::new(listed),
                version: snapshot["version"].as_str().map(str::to_owned),
            };
        }
        // What is known of newer releases is the list's to say (`talia-maintenance`).
        snapshot["versionAdvisory"] = json!({
            "status": "unknown",
            "currentVersion": snapshot["version"],
            "latestVersion": null,
            "updateCommand": null,
            "canUpdate": false,
            "canInstallVersion": false,
            "checkedAt": iso(now),
            "message": null,
        });
        snapshot
    }

    /// Whether the server keeps the login and has a Codex for it.
    fn runs_managed(&self) -> bool {
        self.instance.settings.managed && self.host.managed.is_some()
    }

    fn snapshot(&self, mut found: Found) -> Value {
        let settings = &self.instance.settings;
        if !settings.enabled {
            let message = "Codex is disabled in T3 Code settings.";
            found = Found::without_account(false, "disabled", message.to_owned());
        }
        // An account that the server keeps has only what OpenAI lists for it.
        let own = (!settings.managed).then_some(&settings.custom_models[..]);
        let models = with_custom(found.models, own.unwrap_or_default());
        let mut models = with_defaults(models, found.config.as_ref(), found.without_cyber);
        let known = self.host.manifest.provider_catalog(DRIVER);
        provider_catalog::classify(&mut models, known.as_ref(), |slug| family(slug).to_owned());
        let missing = catalog::needing_update(found.version.as_deref(), known.as_ref(), &models);
        let mut out = json!({
            "displayName": "Codex",
            "continuation": { "groupKey": self.instance.continuation_key() },
            "showInteractionModeToggle": true,
            "reportsContextWindow": true,
            "investigatesCheckout": true,
            // An account that cannot be used has no sign-in either, but only with
            // this does the app show why.
            "setup": {
                "canAuthenticate": true,
                // OpenAI's script installs the command, and the server the Codex
                // of the accounts that it keeps.
                "canInstall": if settings.managed {
                    self.runs_managed()
                } else {
                    matches!(settings.binary_path.trim(), "" | "codex")
                },
            },
            "enabled": settings.enabled,
            "installed": found.installed,
            "version": found.version,
            "status": found.status,
            "auth": found.auth,
            "models": models,
            "slashCommands": if settings.enabled { commands(settings.managed) } else { json!([]) },
            "skills": found.skills,
        });
        if self.runs_managed() {
            let home = &self.instance.home;
            out["runtimePaths"] = json!({ "homePath": home.shared, "shadowHomePath": home.own });
        }
        if let Some(message) = found.message {
            out["message"] = message.into();
        }
        if !missing.is_empty() {
            out["updateRequiredModels"] = missing.into();
        }
        if let Some(usage) = found.usage {
            out["usageLimits"] = usage;
        }
        if let Some(modes) = found.modes {
            out["supportedRuntimeModes"] = json!(modes);
        }
        out
    }

    async fn probe(&self, checked_at: &str) -> Found {
        if self.instance.settings.managed {
            return Found::without_account(false, "error", NOT_YET.to_owned());
        }
        self.probe_with(&self.instance, checked_at).await
    }

    async fn probe_with(&self, instance: &Instance, checked_at: &str) -> Found {
        let locks = match instance.prepare().await {
            Ok(locks) => locks,
            Err(error) => return Found::without_account(false, "error", error.to_string()),
        };
        let mut found = self.ask_codex(instance, checked_at).await;
        if !locks.is_empty() && found.status != "error" {
            found.status = "warning";
            let message = found.message.into_iter().chain([own_locks(&locks)]);
            found.message = Some(message.collect::<Vec<_>>().join(" "));
        }
        found
    }

    /// An app-server of its own, that has said who it is.
    async fn open(&self, instance: &Instance) -> Result<(Client, Value), Error> {
        // The catalog is the machine's, so no project's settings may join in.
        let command = instance.app_server(own_folder(), self.host.env.uuids.v4());
        let client = Client::open((self.host.spawn)(&command)?, Arc::new(Deaf));
        let hello = async {
            let params = Some(initialize_params());
            let initialized = client.request("initialize", params).await?;
            client.notify("initialized", None)?;
            Ok(initialized)
        };
        let hello = match timeout(&*self.host.env.clock, LIMIT, hello).await {
            Some(hello) => hello,
            None => Err(Error::InputEnded),
        };
        match hello {
            Ok(initialized) => Ok((client, initialized)),
            Err(error) => {
                client.close().await;
                Err(error)
            }
        }
    }

    async fn ask_codex(&self, instance: &Instance, checked_at: &str) -> Found {
        let settings = &instance.settings;
        let cwd = own_folder();
        let folder = cwd.display().to_string();
        let marker = self.host.env.uuids.v4();
        let command = instance.app_server(cwd, marker);
        let spawned_at = self.host.env.clock.now_millis();
        let connection = match (self.host.spawn)(&command) {
            Ok(connection) => connection,
            Err(error) => {
                // Most often it is not installed. The page says so; upstream logs nothing.
                tracing::info!(%error, "Codex did not start");
                let hint = if settings.binary_path == "codex" {
                    " Installing ChatGPT or Codex desktop may not add codex to PATH."
                } else {
                    " Make sure the configured executable exists and can be run."
                };
                let message = format!(
                    "Could not start Codex CLI (`{}`). Check Settings → Providers → Codex → Binary path on the server.{hint}",
                    settings.binary_path
                );
                return Found::without_account(false, "error", message);
            }
        };
        let client = Client::open(connection, Arc::new(Deaf));
        let clock = &self.host.env.clock;
        let check = Check {
            folder: &folder,
            spawned_at,
            checked_at,
        };
        let asked = timeout(&**clock, LIMIT, self.ask(&client, &check)).await;
        self.stop_after_startup_work(client).await;
        match asked {
            None => {
                let message = "Timed out while checking Codex app-server provider status.";
                Found::without_account(true, "error", message.to_owned())
            }
            Some(Err(error)) => {
                let message = format!("Codex app-server provider probe failed: {error}.");
                let mut found = Found::without_account(true, "error", message);
                found.version = self.cli_version(instance).await;
                found
            }
            Some(Ok(found)) => found,
        }
    }

    /// `stopCodexAfterStartupWork`: Codex runs git, and ssh below it, for
    /// plugin marketplaces as it starts, and exits without waiting. Stopping it
    /// then can strand ssh in a request to the SSH agent. The answer does not
    /// wait for this.
    async fn stop_after_startup_work(&self, client: Client) {
        if !client.control().busy().await {
            client.close().await;
            return;
        }
        let clock = Arc::clone(&self.host.env.clock);
        let left = Lingering(client);
        let mut lingering = self
            .lingering
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        while lingering.try_join_next().is_some() {}
        lingering.spawn(async move {
            let quiet = async {
                while left.0.control().busy().await {
                    clock.sleep(STARTUP_POLL).await;
                }
            };
            timeout(&*clock, STARTUP_GRACE, quiet).await;
            left.0.close().await;
        });
    }

    /// `probeCodexCliVersion`: an old Codex can exit before it says which one
    /// it is.
    async fn cli_version(&self, instance: &Instance) -> Option<String> {
        regex!(
            VERSION,
            r"^(?:codex-cli[ \t]+)?v?([0-9]+\.[0-9]+\.[0-9]+(?:-[0-9A-Za-z.-]+)?)[ \t]*(?:\r?\n)?$"
        );
        let args = vec!["--version".to_owned()];
        let marker = self.host.env.uuids.v4();
        let command = instance.command(args, own_folder(), marker);
        let ran = exec::run(&self.host, &command, "");
        let ran = timeout(&*self.host.env.clock, VERSION_LIMIT, ran).await?;
        let ran = ran.ok().filter(|ran| ran.code == Some(0))?;
        Some(VERSION.captures(&ran.stdout)?[1].to_owned())
    }

    async fn ask(&self, client: &Client, check: &Check<'_>) -> Result<Found, Error> {
        let clock = &self.host.env.clock;
        let deadline = clock.sleep(LIMIT.saturating_sub(MARGIN));
        let initialized = client
            .request("initialize", Some(initialize_params()))
            .await?;
        client.notify("initialized", None)?;
        regex!(VERSION, r"/([^\s]+)");
        let agent = initialized["userAgent"].as_str().unwrap_or_default();
        let version = VERSION.captures(agent).map(|found| found[1].to_owned());

        let answer = client.request("account/read", Some(json!({}))).await?;
        let account = &answer["account"];
        let failed = |message| limits::unavailable(check.checked_at, "probeFailed", message);
        let mut found = Found {
            installed: true,
            version,
            status: "ready",
            auth: json!({}),
            message: None,
            models: Vec::new(),
            skills: Vec::new(),
            modes: None,
            usage: None,
            config: None,
            without_cyber: false,
        };
        let is_managed = self.instance.settings.managed;
        if account.is_null() && answer["requiresOpenaiAuth"] == true && !is_managed {
            let message = self.signed_out();
            found.status = "error";
            found.auth = json!({ "status": "unauthenticated" });
            found.usage = Some(failed(Some(&message)));
            found.message = Some(message);
            return Ok(found);
        }
        let mut models = None;
        let mut config = None;
        let mut native = false;
        let mut usage: Option<Result<Value, Error>> = None;
        let rest = async {
            tokio::join!(
                async {
                    models = all_models(client).await.ok();
                    if models.is_some() && account["type"] == "chatgpt" {
                        let home = initialized["codexHome"].as_str().unwrap_or_default();
                        if self.catalog_is_new(home, check.spawned_at).await
                            && let Ok(again) = all_models(client).await
                        {
                            models = Some(again);
                        }
                    }
                },
                async {
                    let params = json!({ "cwds": [check.folder] });
                    if let Ok(answer) = client.request("skills/list", Some(params)).await {
                        found.skills = skills(&answer, check.folder);
                    }
                },
                async {
                    config = self.read_config(client).await;
                    // Only a confirmed native route may show the login's quota.
                    native = { config.as_ref() }
                        .is_some_and(|config| routes::spends_native_quota(&answer, config));
                    if native {
                        usage = Some(client.request("account/rateLimits/read", None).await);
                    }
                },
                async {
                    let answer = client.request("configRequirements/read", None);
                    let answer = timeout(&**clock, CONFIG_LIMIT, answer).await;
                    found.modes = answer
                        .and_then(Result::ok)
                        .and_then(|answer| modes(&answer));
                },
            );
        };
        tokio::select! {
            () = rest => {}
            () = deadline => {}
        }
        let read = usage.as_ref().and_then(|usage| usage.as_ref().ok());
        found.auth = auth(account, read);
        if let Some(endpoint) = config.as_ref().and_then(routes::custom_endpoint) {
            found.auth["endpoint"] = endpoint.into();
        }
        found.usage = Some(match &usage {
            _ if !native => limits::unavailable(check.checked_at, "unsupported", None),
            None => failed(Some(limits::NO_ANSWER)),
            Some(Err(error)) => failed(Some(&limits::failure(error))),
            Some(Ok(answer)) => limits::of_answer(answer, check.checked_at),
        });
        // An unread config cannot rule out an API key with the programs off.
        found.without_cyber = account["type"] == "apiKey"
            && config.as_ref().is_none_or(|config| {
                config["features"]["api_key_cyber_access_programs"] == Value::Bool(false)
            });
        found.config = config;
        match models {
            Some(models) => found.models = models,
            None => {
                found.status = "warning";
                let message = "Codex did not return its model catalog in time.";
                found.message = Some(message.to_owned());
            }
        }
        Ok(found)
    }

    async fn read_config(&self, client: &Client) -> Option<Value> {
        let answer = client.request("config/read", Some(json!({ "includeLayers": false })));
        let answer = timeout(&*self.host.env.clock, CONFIG_LIMIT, answer).await?;
        Some(answer.ok()?["config"].take())
    }

    /// `requestCodexChatGptModels`: every client on the machine shares the file
    /// with the catalogue, and each gets one of its own. So the list counts
    /// once this app-server has written it.
    async fn catalog_is_new(&self, home: &str, spawned_at: i64) -> bool {
        let clock = &self.host.env.clock;
        let path = PathBuf::from(home).join("models_cache.json");
        let written = async {
            loop {
                let text = tokio::fs::read_to_string(&path).await.unwrap_or_default();
                let stamp: Value = serde_json::from_str(&text).unwrap_or_default();
                let at = stamp["fetched_at"].as_str();
                let at = at.and_then(talia_prims::datetime::DateTimeUtc::parse);
                if at.is_some_and(|at| at.millis() >= spawned_at) {
                    return;
                }
                clock.sleep(CATALOG_POLL).await;
            }
        };
        let is_new = timeout(&**clock, CATALOG_LIMIT, written).await.is_some();
        if !is_new {
            tracing::warn!(
                "Codex did not refresh its model catalog in time; using the cached catalog."
            );
        }
        is_new
    }

    /// `probeCodexUsageLimits`. `None` without a login.
    async fn ask_limits(&self, client: &Client, checked_at: &str) -> Result<Option<Value>, Error> {
        let (account, config) = tokio::join!(
            client.request("account/read", Some(json!({}))),
            self.read_config(client),
        );
        let answer = account?;
        let account = &answer["account"];
        if account.is_null() && answer["requiresOpenaiAuth"] == true {
            return Ok(None);
        }
        let failed = |message| limits::unavailable(checked_at, "probeFailed", Some(message));
        let mut usage = None;
        let mut limits = match config {
            None => failed("Codex did not answer the config request."),
            Some(config) if !routes::spends_native_quota(&answer, &config) => {
                limits::unavailable(checked_at, "unsupported", None)
            }
            Some(_) => match client.request("account/rateLimits/read", None).await {
                Ok(answer) => limits::of_answer(usage.insert(answer), checked_at),
                Err(error) => failed(&limits::failure(&error)),
            },
        };
        // Only the limits know the plan of today and the workspace.
        let mut read = auth(account, usage.as_ref());
        if let Some(read) = read.as_object_mut() {
            read.retain(|key, _| {
                key == "email" || (usage.is_some() && key != "status" && key != "type")
            });
            if !read.is_empty() {
                limits["auth"] = json!(read);
            }
        }
        Ok(Some(limits))
    }

    fn signed_out(&self) -> String {
        let Some(home) = self.instance.home.effective() else {
            return "Codex CLI is not signed in. Sign in from Codex's provider settings, or run `codex login`.".to_owned();
        };
        let home = Value::from(home.display().to_string());
        format!(
            "Codex CLI is not signed in. Sign in from Codex's provider settings, or run `codex login` with CODEX_HOME set to {}.",
            talia_json::stringify(&home)
        )
    }
}

/// One check, as its parts need it.
struct Check<'a> {
    folder: &'a str,
    spawned_at: i64,
    checked_at: &'a str,
}

fn own_folder() -> PathBuf {
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/"))
}

/// `CODEX_SLASH_COMMANDS`. A managed Codex is offered no `/feedback` (`CodexManagedProvider.ts`).
fn commands(managed: bool) -> Value {
    let mut commands = json!([
        {
            "name": "compact",
            "description": "Summarize the conversation and reduce context usage",
        },
        {
            "name": "goal",
            "description": "Set a goal Codex keeps working toward until it is done",
            "input": { "hint": "Objective, or pause, resume, clear" },
        },
        {
            "name": "feedback",
            "description": "Send this thread and Codex logs to OpenAI",
            "input": { "hint": "Describe the issue (optional)" },
        },
    ]);
    if let Some(commands) = commands.as_array_mut().filter(|_| managed) {
        commands.retain(|command| command["name"] != "feedback");
    }
    commands
}

/// Upstream would have removed them.
fn own_locks(locks: &[PathBuf]) -> String {
    let locks = locks.iter().map(|path| format!("'{}'", path.display()));
    format!(
        "This Codex account does not share these locks with the other accounts: {}. Quit the Codex programs that use this account, then remove them. They are replaced by links.",
        locks.collect::<Vec<_>>().join(", ")
    )
}

/// `accountProbeStatus`. `usage` is the answer about the limits, which knows
/// the plan of today: the login keeps the one it was made with.
fn auth(account: &Value, usage: Option<&Value>) -> Value {
    let Some(kind) = account["type"].as_str() else {
        return json!({ "status": "unknown" });
    };
    let mut auth = json!({ "status": "authenticated", "type": kind });
    let label = match kind {
        "apiKey" => Some("OpenAI API Key"),
        "amazonBedrock" => Some("Amazon Bedrock"),
        "gcp" => Some("Google Cloud Vertex AI"),
        "chatgpt" => { usage.and_then(|usage| usage["rateLimits"]["planType"].as_str()) }
            .filter(|plan| *plan != "unknown")
            .and_then(plan_label)
            .or_else(|| plan_label(account["planType"].as_str().unwrap_or_default())),
        _ => None,
    };
    if let Some(label) = label {
        auth["label"] = label.into();
    }
    if kind == "chatgpt"
        && let Some(email) = account["email"].as_str().filter(|email| !email.is_empty())
    {
        auth["email"] = email.into();
    }
    let workspace = usage.and_then(|usage| usage["accountId"].as_str());
    if let Some(workspace) = workspace.map(js::trim).filter(|id| !id.is_empty()) {
        auth["workspaceId"] = workspace.into();
    }
    auth
}

/// `codexPlanLabel`.
pub fn plan_label(plan: &str) -> Option<&'static str> {
    Some(match plan {
        "free" => "ChatGPT Free Subscription",
        "go" => "ChatGPT Go Subscription",
        "plus" => "ChatGPT Plus Subscription",
        "pro" => "ChatGPT Pro 200 Subscription",
        "prolite" => "ChatGPT Pro 100 Subscription",
        "promax" => "ChatGPT Pro 500 Subscription",
        "self_serve_business_prolite" => "ChatGPT Business Premium Subscription",
        "team" | "self_serve_business_usage_based" | "business" => "ChatGPT Business Subscription",
        "ent26" | "enterprise_cbp_automation" | "enterprise_cbp_usage_based" | "enterprise" => {
            "ChatGPT Enterprise Subscription"
        }
        "edu" | "edu_plus" | "edu_pro" => "ChatGPT Edu Subscription",
        "unknown" => "ChatGPT Subscription",
        _ => return None,
    })
}

/// `requestAllCodexModels`.
async fn all_models(client: &Client) -> Result<Vec<Value>, Error> {
    let mut models = Vec::new();
    let mut params = json!({});
    loop {
        let page = client.request("model/list", Some(params)).await?;
        models.extend(page["data"].as_array().into_iter().flatten().map(model));
        match page["nextCursor"]
            .as_str()
            .filter(|cursor| !cursor.is_empty())
        {
            Some(cursor) => params = json!({ "cursor": cursor }),
            None => return Ok(with_preferred(models)),
        }
    }
}

/// `codexDefaultReasoningEffortOverride`.
pub(crate) fn default_effort(model: &str) -> Option<&'static str> {
    (family(model) == "gpt-6-astra").then_some("medium")
}

/// `codexModelFamily`.
pub(crate) fn family(slug: &str) -> &str {
    match slug.strip_prefix("openai.") {
        Some(rest) if rest.starts_with("gpt-") => rest,
        _ => slug,
    }
}

/// `applyPreferredCodexDefaultModel`.
fn with_preferred(mut models: Vec<Value>) -> Vec<Value> {
    let slug = |model: &Value| model["slug"].as_str().unwrap_or_default().to_owned();
    let preferred = PREFERRED.iter().find_map(|wanted| {
        let found = models.iter().find(|model| family(&slug(model)) == *wanted);
        found.map(slug)
    });
    if let Some(preferred) = preferred {
        for model in &mut models {
            let is_it = slug(model) == preferred;
            if let Some(model) = model.as_object_mut() {
                model.shift_remove("isDefault");
                if is_it {
                    model.insert("isDefault".into(), true.into());
                }
            }
        }
    }
    models
}

/// One of `parseCodexModelListResponse`.
fn model(native: &Value) -> Value {
    let mut out = json!({
        "slug": native["model"],
        "name": native["displayName"],
        "isCustom": false,
    });
    if native["isDefault"] == true {
        out["isDefault"] = true.into();
    }
    let mut modalities = native["inputModalities"].as_array().into_iter().flatten();
    if modalities.any(|modality| modality == "audio") {
        out["supportsAudioInput"] = true.into();
    }
    out["capabilities"] = json!({ "optionDescriptors": descriptors(native) });
    out
}

fn option(id: &str, label: &str, is_default: bool) -> Value {
    let mut out = json!({ "id": id, "label": label });
    if is_default {
        out["isDefault"] = true.into();
    }
    out
}

/// `mapCodexModelCapabilities`.
fn descriptors(native: &Value) -> Vec<Value> {
    let list = |key: &str| native[key].as_array().cloned().unwrap_or_default();
    let mut out = Vec::new();

    let slug = native["model"].as_str().unwrap_or_default();
    let default = default_effort(slug).or_else(|| native["defaultReasoningEffort"].as_str());
    let efforts: Vec<String> = list("supportedReasoningEfforts")
        .iter()
        .filter_map(|it| it["reasoningEffort"].as_str().map(str::to_owned))
        .collect();
    if !efforts.is_empty() {
        let options = efforts.iter().map(|effort| {
            let label = match effort.as_str() {
                "none" => "None",
                "minimal" => "Minimal",
                "low" => "Low",
                "medium" => "Medium",
                "high" => "High",
                "xhigh" => "Extra High",
                "max" => "Max",
                "ultra" => "Ultra",
                "persistent" => "Persistent",
                other => other,
            };
            option(effort, label, Some(effort.as_str()) == default)
        });
        let mut descriptor = json!({
            "id": "reasoningEffort",
            "label": "Reasoning",
            "type": "select",
            "options": options.collect::<Vec<_>>(),
        });
        if let Some(default) = default.filter(|it| efforts.iter().any(|effort| effort == it)) {
            descriptor["currentValue"] = default.into();
        }
        out.push(descriptor);
    }

    let mut tiers = list("serviceTiers");
    if tiers.is_empty() {
        let speeds = list("additionalSpeedTiers");
        let speeds = speeds.iter().filter_map(Value::as_str);
        tiers = speeds
            .map(|id| {
                let name = if id == "fast" { "Fast" } else { id };
                json!({ "id": id, "name": name, "description": "" })
            })
            .collect();
    }
    if !tiers.is_empty() {
        let known = native["defaultServiceTier"].as_str();
        let default = known
            .filter(|id| tiers.iter().any(|tier| tier["id"] == *id))
            .unwrap_or("default");
        let mut options = vec![option("default", "Standard", default == "default")];
        options.extend(tiers.iter().map(|tier| {
            let id = tier["id"].as_str().unwrap_or_default();
            let description = match id {
                "ultrafast" => "Even faster, more expensive",
                _ => tier["description"].as_str().unwrap_or_default(),
            };
            let mut out = json!({ "id": id, "label": tier["name"] });
            if !description.is_empty() {
                out["description"] = description.into();
            }
            if default == id {
                out["isDefault"] = true.into();
            }
            out
        }));
        out.push(json!({
            "id": "serviceTier",
            "label": "Service Tier",
            "type": "select",
            "options": options,
            "currentValue": default,
        }));
    }

    let programs = native["availableAccessPrograms"]["cyber"].as_array();
    let programs: Vec<&str> = { programs.into_iter().flatten() }
        .filter_map(Value::as_str)
        .collect();
    if let Some(first) = programs.first() {
        let has_standard = programs.contains(&"standard");
        let default = if has_standard { "standard" } else { first };
        // It stays there to opt out with.
        let standard = (!has_standard).then_some("standard");
        let options = standard.into_iter().chain(programs.iter().copied());
        let options = options.map(|program| {
            let label = match program {
                "standard" => "Standard",
                "daybreakBlue" => "Daybreak Blue",
                "daybreakRed" => "Daybreak Red",
                other => other,
            };
            option(program, label, program == default)
        });
        out.push(json!({
            "id": "cyberAccessProgram",
            "label": "Cyber Access",
            "type": "select",
            "options": options.collect::<Vec<_>>(),
            "currentValue": default,
        }));
    }
    out
}

/// `withConfiguredSelectDefault` for one option.
fn choose(descriptor: &mut Value, value: &str) {
    descriptor["currentValue"] = value.into();
    for option in descriptor["options"].as_array_mut().into_iter().flatten() {
        let is_it = option["id"] == value;
        if let Some(option) = option.as_object_mut() {
            option.shift_remove("isDefault");
            if is_it {
                option.insert("isDefault".into(), true.into());
            }
        }
    }
}

/// `applyConfiguredCodexServiceTier` and `applyConfiguredCodexCyberAccess`: the
/// user's Codex configuration has defaults of its own.
fn with_defaults(
    mut models: Vec<Value>,
    config: Option<&Value>,
    without_cyber: bool,
) -> Vec<Value> {
    let tier = config.and_then(|config| config["service_tier"].as_str());
    let tier = tier.filter(|tier| !tier.is_empty());
    let daybreak = config.map(|config| config["daybreak"] == true);
    for model in &mut models {
        let is_custom = model["isCustom"] == true;
        let descriptors = model.pointer_mut("/capabilities/optionDescriptors");
        let Some(descriptors) = descriptors.and_then(Value::as_array_mut) else {
            continue;
        };
        // Without the option no turn sends a program.
        let is_cyber = |it: &Value| it["id"] == "cyberAccessProgram" && it["type"] == "select";
        descriptors.retain(|it| !(is_cyber(it) && (is_custom || without_cyber)));
        for descriptor in descriptors {
            let offers = |id: &str| {
                let options = descriptor["options"].as_array();
                options.is_some_and(|options| options.iter().any(|option| option["id"] == id))
            };
            if is_cyber(descriptor) {
                match daybreak {
                    Some(true) => {
                        let programs = ["daybreakBlue", "daybreakRed"];
                        if let Some(program) = programs.into_iter().find(|id| offers(id)) {
                            choose(descriptor, program);
                        }
                    }
                    Some(false) => {}
                    // Without a default only what the user chose is sent.
                    None => {
                        choose(descriptor, "");
                        if let Some(descriptor) = descriptor.as_object_mut() {
                            descriptor.shift_remove("currentValue");
                        }
                    }
                }
            } else if descriptor["id"] == "serviceTier"
                && descriptor["type"] == "select"
                && let Some(tier) = tier
            {
                // The first that fits, in the order of the options.
                let fits = |id: &str| id == tier || (tier == "fast" && id == "priority");
                let options = descriptor["options"].as_array().into_iter().flatten();
                let found = { options.filter_map(|option| option["id"].as_str()) }
                    .find(|id| fits(id))
                    .map(str::to_owned);
                if let Some(found) = found {
                    choose(descriptor, &found);
                }
            }
        }
    }
    models
}

/// `providerModelsFromSettings` with the first model's options for a slug
/// that has none of its own.
fn with_custom(mut models: Vec<Value>, custom: &[Value]) -> Vec<Value> {
    let known = { models.iter().map(|it| &it["capabilities"]) }.find(|it| !it.is_null());
    let known = known.cloned().unwrap_or_default();
    for entry in custom {
        let text = |value: &Value| {
            let text = value.as_str().map(js::trim).unwrap_or_default();
            Some(text.to_owned()).filter(|text| !text.is_empty())
        };
        let Some(slug) = text(entry).or_else(|| text(&entry["slug"])) else {
            continue;
        };
        let name = text(&entry["name"]).unwrap_or_else(|| slug.clone());
        if let Some(model) = models.iter_mut().find(|it| it["slug"] == slug.as_str()) {
            if name != slug {
                model["name"] = name.into();
            }
            continue;
        }
        let own = &entry["capabilities"];
        models.push(json!({
            "slug": slug,
            "name": name,
            "isCustom": true,
            "capabilities": if own.is_null() { &known } else { own },
        }));
    }
    models
}

/// `parseCodexSkillsListResponse`.
fn skills(answer: &Value, cwd: &str) -> Vec<Value> {
    let entries = answer["data"].as_array().map(Vec::as_slice).unwrap_or(&[]);
    let own = entries.iter().find(|entry| entry["cwd"] == cwd);
    let entries = own.map_or(entries, std::slice::from_ref);
    let skills = entries
        .iter()
        .filter_map(|entry| entry["skills"].as_array());
    skills
        .flatten()
        .map(|skill| {
            let mut out = json!({
                "name": skill["name"],
                "path": skill["path"],
                "enabled": skill["enabled"],
            });
            let interface = &skill["interface"];
            let short = match &skill["shortDescription"] {
                Value::Null => &interface["shortDescription"],
                short => short,
            };
            for (key, value) in [
                ("description", &skill["description"]),
                ("scope", &skill["scope"]),
                ("displayName", &interface["displayName"]),
                ("shortDescription", short),
            ] {
                if value.as_str().is_some_and(|text| !text.is_empty()) {
                    out[key] = value.clone();
                }
            }
            out
        })
        .collect()
}

/// `codexSupportedRuntimeModes`.
fn modes(answer: &Value) -> Option<Vec<&'static str>> {
    let allowed = answer["requirements"]["allowedSandboxModes"].as_array()?;
    let modes: Vec<_> = [
        ("approval-required", "read-only"),
        ("auto-accept-edits", "workspace-write"),
        ("auto", "workspace-write"),
        ("full-access", "danger-full-access"),
    ]
    .into_iter()
    .filter(|(_, sandbox)| allowed.iter().any(|it| it == sandbox))
    .map(|(mode, _)| mode)
    .collect();
    Some(modes).filter(|modes| !modes.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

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
