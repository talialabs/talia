//! `provider.install.start`, `.subscribe`, `.cancel` and `.remove`: which
//! installer an instance has, and what the clients are told.

use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_antigravity::launch::add_install_path;
use talia_antigravity::managed::{self, Runtimes};
use talia_app::{
    Feature, Need, Phase as StartPhase, Registry, RpcError, RpcRequest, RpcSink, ServerOptions,
    Streaming, Want,
};
use talia_claude::launch::expand_home;
use talia_claude::settings::{set, var};
use talia_claude_cli::Env;
use talia_claude_cli::executable::find_on_path;
use talia_codex::managed::Programs;
use talia_kernel::{AgentDownloads, ProviderSnapshots, SettingsReader};
use talia_providers::config::{self, Instance};
use tokio::sync::broadcast::{Receiver, error::RecvError};
use tokio_util::sync::CancellationToken;

use crate::Error;
use crate::antigravity::{Installer, Limits, Setup};
use crate::codex::{self, Codex, release as codex_release};
use crate::release::Source;
use crate::state::{InstallState, Phase};
use crate::vendor::{Check, Cli, Fallback, Job, Vendors};

const ANTIGRAVITY: &str = "antigravity";
const CODEX: &str = "codex";

/// A release server on this machine in place of Google's, for tests of the
/// whole server. Any address that is not of this machine is ignored.
const RELEASES: &str = "TALIA_ANTIGRAVITY_RELEASES";

/// The same for Codex, with the release that stands in for the pinned one as
/// `<version>:<sha256>:<bytes>`.
const CODEX_RELEASES: &str = "TALIA_CODEX_RELEASES";
const CODEX_PIN: &str = "TALIA_CODEX_PIN";

const UNAVAILABLE: &str = "Installation is not available for this provider instance.";
const NOT_REMOVED: &str =
    "Could not remove the managed Antigravity runtime. Check for open processes and try again.";
const CUSTOM: &str = "This instance uses a custom executable. Clear its binary path to manage installation in T3 Code.";
const NOT_OURS: &str =
    "T3 Code did not install this CLI, so it cannot remove it. Use the vendor's uninstall steps.";

/// What installs an instance's program.
enum Route {
    /// Google's script, then the server's own runtime.
    Antigravity(Env),
    /// The vendor's script.
    Vendor(Cli, Env),
    /// The server's own Codex, for an account whose login it keeps.
    Codex,
}

/// What [`Installs`] works with.
pub struct Parts {
    pub antigravity: Arc<Installer>,
    pub codex: Arc<Codex>,
    pub vendors: Arc<Vendors>,
    /// The environment of the server, which each instance adds to.
    pub host: Env,
    pub home: PathBuf,
    pub settings: Option<Arc<dyn SettingsReader>>,
    pub snapshots: Option<Arc<dyn ProviderSnapshots>>,
}

pub struct Installs(Parts);

/// The server's own runtime, behind Google's script.
struct Managed(Arc<Installer>);

#[async_trait]
impl Fallback for Managed {
    async fn start(&self) -> Result<InstallState, Error> {
        self.0.start().await
    }

    fn watch(&self) -> (InstallState, Receiver<InstallState>) {
        self.0.watch()
    }

    async fn cancel(&self, operation: &str) -> Result<(), Error> {
        self.0.cancel(operation).await.map(drop)
    }
}

/// The `binaryPath` of an instance, if it is set.
fn binary(instance: &Instance) -> Option<&str> {
    let path = instance.config("binaryPath")?.as_str()?.trim();
    (!path.is_empty()).then_some(path)
}

/// Puts the instance's variables into `env`. A secret nobody resolved is taken
/// away: neither set empty, nor left to the server's own.
fn add_variables(env: &mut Env, instance: &Instance) {
    for variable in instance.entry.environment.iter().flatten() {
        if variable.secret.is_some() {
            env.remove(std::ffi::OsStr::new(variable.name.as_str()));
        } else {
            set(env, variable.name.as_str(), variable.value.as_str());
        }
    }
}

/// What an instance's `binaryPath` names: the path as written, with `~` taken
/// for its home, and where its own `PATH` finds it.
fn named_programs(instance: &Instance, host: &Env, home: &Path) -> Vec<PathBuf> {
    let Some(written) = binary(instance) else {
        return Vec::new();
    };
    let mut env = host.clone();
    add_variables(&mut env, instance);
    let own = var(&env, "HOME").filter(|own| !own.is_empty());
    let home = own.map_or_else(|| home.to_owned(), PathBuf::from);
    let expanded = expand_home(written, &home);
    let found = find_on_path(&expanded, &env);
    std::iter::once(PathBuf::from(expanded))
        .chain(found)
        .collect()
}

/// `ProviderSetupError`.
fn failure(instance: &str, operation: &str, detail: &str) -> RpcError {
    RpcError::Fail(json!({
        "_tag": "ProviderSetupError",
        "instanceId": instance,
        "operation": operation,
        "detail": detail,
    }))
}

fn wire(state: &InstallState) -> Value {
    serde_json::to_value(state).unwrap_or_default()
}

fn answer(id: &str, state: Result<InstallState, Error>) -> Result<Value, RpcError> {
    state
        .map(|state| wire(&state))
        .map_err(|error| failure(id, error.operation, &error.detail))
}

/// The next state after a change that was heard, `None` when there will be none.
fn heard(
    changed: Result<InstallState, RecvError>,
    current: impl FnOnce() -> InstallState,
) -> Option<InstallState> {
    match changed {
        Ok(state) => Some(state),
        Err(RecvError::Lagged(_)) => Some(current()),
        Err(RecvError::Closed) => None,
    }
}

impl Installs {
    #[must_use]
    pub fn new(parts: Parts) -> Self {
        Self(parts)
    }

    fn instances(&self) -> Vec<Instance> {
        let settings = match &self.0.settings {
            Some(settings) => settings.current(),
            None => Arc::new(config::default_settings()),
        };
        config::instances(&settings)
    }

    /// What an instance's installer and program get to see: the server's
    /// environment, the instance's variables and the vendors' folder.
    fn environment(&self, instance: &Instance) -> Env {
        let mut env = self.0.host.clone();
        add_variables(&mut env, instance);
        add_install_path(&mut env, &self.0.home);
        env
    }

    /// `requireRoute`
    fn route(&self, id: &str, operation: &str, refuses_custom: bool) -> Result<Route, RpcError> {
        let unavailable = || failure(id, operation, UNAVAILABLE);
        let instances = self.instances();
        let instance = instances
            .iter()
            .find(|instance| instance.id.as_str() == id)
            .ok_or_else(unavailable)?;
        // The command a driver runs when no path was chosen.
        let usual = match instance.driver() {
            ANTIGRAVITY => None,
            CODEX => Some("codex"),
            config::CLAUDE => Some("claude"),
            _ => return Err(unavailable()),
        };
        if refuses_custom && binary(instance).is_some_and(|it| Some(it) != usual) {
            return Err(failure(id, operation, CUSTOM));
        }
        let env = self.environment(instance);
        let mode = instance.config("setupMode").and_then(Value::as_str);
        Ok(match instance.driver() {
            ANTIGRAVITY => Route::Antigravity(env),
            // Upstream's private download of Codex.
            CODEX if mode == Some("managed") => Route::Codex,
            CODEX => Route::Vendor(Cli::Codex, env),
            _ => Route::Vendor(Cli::Claude, env),
        })
    }

    async fn start_antigravity(&self, env: Env) -> Result<InstallState, Error> {
        let Parts {
            antigravity,
            vendors,
            ..
        } = &self.0;
        let script = vendors.state(Cli::Antigravity);
        // A running vendor install owns the work, even after its fallback made
        // a runtime. A runtime that is there keeps its own updates, and an
        // `agy` that serves means the user asked for the server's own.
        let own = !script.is_running()
            && (antigravity.state().can_remove
                || vendors
                    .serving_agy(&env, antigravity.managed())
                    .await
                    .is_some());
        if own {
            return antigravity.start().await;
        }
        let job = Job {
            cli: Cli::Antigravity,
            env,
            check: Check::ServingAgy {
                managed: antigravity.managed().to_owned(),
            },
            fallback: Some(Arc::new(Managed(Arc::clone(antigravity)))),
        };
        vendors.start(job).await
    }

    /// `provider.install.start`
    ///
    /// # Errors
    /// `ProviderSetupError` when there is nothing to install.
    pub async fn start(&self, id: &str) -> Result<Value, RpcError> {
        let started = match self.route(id, "install", true)? {
            Route::Antigravity(env) => self.start_antigravity(env).await,
            Route::Vendor(cli, env) => {
                let job = Job {
                    cli,
                    env,
                    check: Check::Answers,
                    fallback: None,
                };
                self.0.vendors.start(job).await
            }
            Route::Codex => self.0.codex.start().await,
        };
        answer(id, started)
    }

    /// `provider.install.cancel`
    ///
    /// # Errors
    /// `ProviderSetupError` when that is not the current operation.
    pub async fn cancel(&self, id: &str, operation: &str) -> Result<Value, RpcError> {
        let cancelled = match self.route(id, "cancel-install", false)? {
            Route::Antigravity(_) => {
                let script = self.0.vendors.cancel(Cli::Antigravity, operation).await;
                match script {
                    Ok(state) => Ok(state),
                    // Not the script's: the runtime's own.
                    Err(_) => self.0.antigravity.cancel(operation).await,
                }
            }
            Route::Vendor(cli, _) => self.0.vendors.cancel(cli, operation).await,
            Route::Codex => self.0.codex.cancel(operation).await,
        };
        answer(id, cancelled)
    }

    /// `provider.install.remove`
    ///
    /// # Errors
    /// `ProviderSetupError` when it is in use or cannot be removed.
    pub async fn remove(self: &Arc<Self>, id: &str) -> Result<Value, RpcError> {
        let route = self.route(id, "remove-install", true)?;
        if matches!(route, Route::Vendor(..)) {
            return Err(failure(id, "remove-install", NOT_OURS));
        }
        // A program that an instance names keeps the runtime it lies in.
        let protected: Vec<PathBuf> = self
            .instances()
            .iter()
            .flat_map(|instance| named_programs(instance, &self.0.host, &self.0.home))
            .collect();
        // On its own task: a client that goes away does not leave it half done.
        let this = Arc::clone(self);
        let removal = tokio::spawn(async move {
            if matches!(route, Route::Codex) {
                let removed = this.0.codex.remove(protected).await;
                if removed.is_ok() {
                    this.refresh_codex(false).await;
                }
                return removed;
            }
            let removed = this.0.antigravity.remove(protected).await;
            if removed.is_ok() {
                this.refresh_antigravity(false).await;
            }
            removed
        });
        let state = removal
            .await
            .map_err(|_| failure(id, "remove", NOT_REMOVED))?
            .map_err(|error| failure(id, error.operation, &error.detail))?;
        Ok(wire(&state))
    }

    /// `provider.install.subscribe`: the state now and each one after it, until
    /// `cancelled` or the client is gone.
    ///
    /// # Errors
    /// `ProviderSetupError` for an instance that has no installer.
    pub async fn subscribe(
        &self,
        id: &str,
        sink: &mut dyn RpcSink,
        cancelled: &CancellationToken,
    ) -> Result<(), RpcError> {
        match self.route(id, "observe-install", false)? {
            Route::Codex => self.follow_codex(sink, cancelled).await,
            Route::Vendor(cli, _) => {
                let (state, mut changes) = self.0.vendors.watch(cli);
                let mut next = Some(state);
                while let Some(state) = next {
                    if sink.send(vec![wire(&state)]).await.is_err() {
                        break;
                    }
                    next = tokio::select! {
                        changed = changes.recv() => heard(changed, || self.0.vendors.state(cli)),
                        () = cancelled.cancelled() => None,
                    };
                }
            }
            Route::Antigravity(_) => self.follow_antigravity(sink, cancelled).await,
        }
        Ok(())
    }

    async fn follow_codex(&self, sink: &mut dyn RpcSink, cancelled: &CancellationToken) {
        let codex = &self.0.codex;
        // Watching is when the user can act on a newer release.
        if codex.checks_for_updates() {
            let installer = Arc::clone(codex);
            tokio::spawn(async move { installer.check_for_update().await });
        }
        let (state, mut changes) = codex.watch();
        let mut next = Some(state);
        while let Some(state) = next {
            if sink.send(vec![wire(&state)]).await.is_err() {
                break;
            }
            next = tokio::select! {
                changed = changes.recv() => heard(changed, || codex.state()),
                () = cancelled.cancelled() => None,
            };
        }
    }

    /// Looks at the instances again whose Codex the server installs, or at all
    /// of Codex.
    async fn refresh_codex(&self, only_managed: bool) {
        for instance in self.instances() {
            let managed =
                || instance.config("setupMode").and_then(Value::as_str) == Some("managed");
            if instance.driver() == CODEX && (!only_managed || managed()) {
                self.refresh(&instance).await;
            }
        }
    }

    /// An update lookup or a finished update changes what is offered or
    /// installed, and with it what the list of providers says.
    async fn follow_offers(&self, stop: &CancellationToken) {
        let codex = &self.0.codex;
        let (state, mut changes) = codex.watch();
        let mut last = (state.version, state.installed_version);
        loop {
            let changed = tokio::select! {
                changed = changes.recv() => changed,
                () = stop.cancelled() => return,
            };
            let Some(state) = heard(changed, || codex.state()) else {
                return;
            };
            let now = (state.version, state.installed_version);
            if now != last {
                last = now;
                self.refresh_codex(true).await;
            }
        }
    }

    /// The script's operation is the news until the runtime changes and the
    /// script's state goes idle.
    async fn follow_antigravity(&self, sink: &mut dyn RpcSink, cancelled: &CancellationToken) {
        let Parts {
            antigravity,
            vendors,
            ..
        } = &self.0;
        // Watching is when the user can act on a newer release.
        if antigravity.checks_for_updates() {
            let installer = Arc::clone(antigravity);
            tokio::spawn(async move { installer.refresh(false).await });
        }
        let (mut script, mut scripts) = vendors.watch(Cli::Antigravity);
        let (mut own, mut owns) = antigravity.watch();
        loop {
            let shown = if script.phase == Phase::Idle {
                &own
            } else {
                &script
            };
            if sink.send(vec![wire(shown)]).await.is_err() {
                return;
            }
            tokio::select! {
                changed = scripts.recv() => {
                    match heard(changed, || vendors.state(Cli::Antigravity)) {
                        Some(next) => script = next,
                        None => return,
                    }
                }
                changed = owns.recv() => match heard(changed, || antigravity.state()) {
                    Some(next) => own = next,
                    None => return,
                },
                () = cancelled.cancelled() => return,
            }
        }
    }

    /// Looks at the instances again that run the managed runtime.
    async fn refresh_antigravity(&self, only_managed: bool) {
        for instance in self.instances() {
            let uses = instance.driver() == ANTIGRAVITY
                && (!only_managed || (instance.enabled() && binary(&instance).is_none()));
            if uses {
                self.refresh(&instance).await;
            }
        }
    }

    async fn refresh(&self, instance: &Instance) {
        if let Some(snapshots) = &self.0.snapshots
            && let Ok(id) = instance.id.as_str().parse()
        {
            snapshots.refresh(&id).await;
        }
    }

    /// Calls for a look at the instances each time an operation succeeds, one a
    /// client never watched too.
    async fn after_success(
        &self,
        (_, mut changes): (InstallState, Receiver<InstallState>),
        current: impl Fn() -> InstallState,
        stop: &CancellationToken,
        of: Option<Cli>,
    ) {
        let mut checked = None;
        loop {
            let changed = tokio::select! {
                changed = changes.recv() => changed,
                () = stop.cancelled() => return,
            };
            let Some(state) = heard(changed, &current) else {
                return;
            };
            if state.phase != Phase::Succeeded
                || state.operation_id.is_none()
                || state.operation_id == checked
            {
                continue;
            }
            checked.clone_from(&state.operation_id);
            match of {
                None => self.refresh_antigravity(true).await,
                // What its fallback did is heard of the runtime itself.
                Some(Cli::Antigravity) => {
                    if state.source == Some(Some("local")) {
                        self.refresh_antigravity(true).await;
                    }
                }
                Some(cli) => {
                    for instance in self.instances() {
                        if instance.driver() == cli.driver() {
                            self.refresh(&instance).await;
                        }
                    }
                }
            }
        }
    }

    pub async fn follow(self: Arc<Self>, stop: CancellationToken) {
        let Parts {
            antigravity,
            vendors,
            ..
        } = &self.0;
        let script = |cli| {
            self.after_success(
                vendors.watch(cli),
                move || vendors.state(cli),
                &stop,
                Some(cli),
            )
        };
        tokio::join!(
            self.follow_offers(&stop),
            self.after_success(antigravity.watch(), || antigravity.state(), &stop, None),
            script(Cli::Claude),
            script(Cli::Codex),
            script(Cli::Antigravity),
        );
    }

    /// Reads what is installed, as the server starts.
    pub async fn load(&self) {
        tokio::join!(self.0.antigravity.load(), self.0.codex.load());
    }

    /// Ends what still runs, as the server stops.
    pub async fn close(&self) {
        // The scripts first: one may be waiting for the runtime.
        self.0.vendors.close().await;
        self.0.antigravity.close().await;
        self.0.codex.close().await;
    }
}

struct Needs {
    env: Need<talia_kernel::Env>,
    options: Need<ServerOptions>,
    runtimes: Want<Runtimes>,
    settings: Want<dyn SettingsReader>,
    snapshots: Want<dyn ProviderSnapshots>,
}

impl Needs {
    fn installs(&self) -> Arc<Installs> {
        let env = self.env.get();
        let base: &Path = &self.options.get().base_dir;
        let source = std::env::var(RELEASES)
            .ok()
            .and_then(|it| Source::local(&it))
            .unwrap_or_else(Source::google);
        let settings = self.settings.get().cloned();
        let checks = settings.clone();
        let home = std::env::home_dir().unwrap_or_default();
        let vendors = Vendors::new(home.clone(), Arc::clone(&env.clock), Arc::clone(&env.uuids));
        let checks_codex = settings.clone();
        let codex = Codex::new(codex::Setup {
            managed: codex::directory(base),
            source: codex_source(),
            env: talia_claude_cli::process_env(),
            clock: Arc::clone(&env.clock),
            uuids: Arc::clone(&env.uuids),
            update_checks: Box::new(move || {
                checks_codex
                    .as_ref()
                    .is_none_or(|it| it.current().enable_provider_update_checks)
            }),
        });
        let antigravity = Installer::new(Setup {
            managed: managed::directory(base),
            runtimes: self.runtimes.get().cloned().unwrap_or_default(),
            source,
            limits: Limits::default(),
            clock: Arc::clone(&env.clock),
            uuids: Arc::clone(&env.uuids),
            update_checks: Box::new(move || {
                checks
                    .as_ref()
                    .is_none_or(|it| it.current().enable_provider_update_checks)
            }),
        });
        Arc::new(Installs::new(Parts {
            antigravity,
            codex,
            vendors,
            host: talia_claude_cli::process_env(),
            home,
            settings,
            snapshots: self.snapshots.get().cloned(),
        }))
    }
}

/// OpenAI's releases, or those of a server on this machine.
fn codex_source() -> codex_release::Source {
    let local = || {
        let base = std::env::var(CODEX_RELEASES).ok()?;
        let pin = std::env::var(CODEX_PIN).ok()?;
        let mut parts = pin.split(':');
        let pin = codex_release::LocalPin {
            version: parts.next()?.to_owned(),
            sha256: parts.next()?.to_owned(),
            bytes: parts.next()?.parse().ok()?,
        };
        codex_release::Source::local(&base, managed::PLATFORM, managed::ARCH, pin)
    };
    local().unwrap_or_else(|| codex_release::Source::openai(managed::PLATFORM, managed::ARCH))
}

/// The service, once every feature has registered.
#[derive(Clone)]
struct Lazy(Arc<dyn Fn() -> Arc<Installs> + Send + Sync>);

struct Subscribe(Lazy);

/// The server's downloads, for the one-click update
/// (`AntigravityDriver.updateManagedRuntime` and Codex's of
/// `CodexManagedProvider.ts`).
#[async_trait]
impl AgentDownloads for Installs {
    async fn releases(&self, driver: &str) -> (Option<String>, Option<String>) {
        let state = match driver {
            CODEX => {
                let codex = &self.0.codex;
                codex.load().await;
                if codex.checks_for_updates() {
                    codex.check_for_update().await;
                }
                codex.state()
            }
            ANTIGRAVITY => {
                self.0.antigravity.refresh(false).await;
                self.0.antigravity.state()
            }
            _ => return (None, None),
        };
        (state.installed_version, state.version)
    }

    async fn channel_release(&self, driver: &str) -> Option<String> {
        if driver != ANTIGRAVITY {
            return None;
        }
        self.0.antigravity.channel_release().await
    }

    async fn install(
        &self,
        driver: &str,
        told: &(dyn Fn(String) + Send + Sync),
    ) -> Result<(), String> {
        match driver {
            CODEX => {
                let codex = Arc::clone(&self.0.codex);
                let started = codex.start().await.map_err(|error| error.to_string())?;
                let fallback = "Could not update Codex.";
                followed(started, codex.watch(), || codex.state(), told, fallback).await
            }
            ANTIGRAVITY => {
                let installer = Arc::clone(&self.0.antigravity);
                let started = installer.start().await.map_err(|error| error.to_string())?;
                let fallback = "Could not update the Antigravity runtime.";
                let now = || installer.state();
                followed(started, installer.watch(), now, told, fallback).await
            }
            _ => Err("This provider does not support one-click updates.".to_owned()),
        }
    }
}

/// Tells each step of the operation that `started` until it has ended, and says
/// why when it did not succeed. `watched` is taken once it has started: a start
/// tells of what it finds first, which is not of this operation.
async fn followed(
    started: InstallState,
    watched: (InstallState, Receiver<InstallState>),
    now: impl Fn() -> InstallState,
    told: &(dyn Fn(String) + Send + Sync),
    fallback: &str,
) -> Result<(), String> {
    let operation = started.operation_id;
    let (mut state, mut changes) = watched;
    // Downloaded bytes repeat a state many times: each step is told once.
    let mut said = None;
    while state.operation_id == operation && state.is_running() {
        let step = state.message.clone().map(|message| (state.phase, message));
        if let Some((_, message)) = &step
            && step != said
        {
            told(message.clone());
            said = step;
        }
        state = match changes.recv().await {
            Ok(next) => next,
            Err(RecvError::Lagged(_)) => now(),
            Err(RecvError::Closed) => break,
        };
    }
    if state.phase == Phase::Succeeded {
        return Ok(());
    }
    let why = state.message;
    Err(why.unwrap_or_else(|| fallback.to_owned()))
}

/// The service as `talia-providers` asks for the downloads.
struct Download(Lazy);

#[async_trait]
impl AgentDownloads for Download {
    async fn releases(&self, driver: &str) -> (Option<String>, Option<String>) {
        (self.0.0)().releases(driver).await
    }

    async fn channel_release(&self, driver: &str) -> Option<String> {
        (self.0.0)().channel_release(driver).await
    }

    async fn install(
        &self,
        driver: &str,
        told: &(dyn Fn(String) + Send + Sync),
    ) -> Result<(), String> {
        (self.0.0)().install(driver, told).await
    }
}

fn instance_of(payload: &Value) -> Result<&str, RpcError> {
    payload["instanceId"]
        .as_str()
        .ok_or_else(|| RpcError::Die("The call names no provider instance.".to_owned()))
}

#[async_trait]
impl Streaming for Subscribe {
    async fn run(&self, request: RpcRequest, sink: &mut dyn RpcSink) -> Result<(), RpcError> {
        let id = instance_of(&request.payload)?;
        (self.0.0)().subscribe(id, sink, &request.cancelled).await
    }
}

/// Adds `provider.install.*`.
pub struct InstallFeature;

impl Feature for InstallFeature {
    fn name(&self) -> &'static str {
        "install"
    }

    fn register(&self, app: &mut Registry) {
        let needs = Needs {
            env: app.needs::<talia_kernel::Env>(),
            options: app.needs::<ServerOptions>(),
            runtimes: app.wants::<Runtimes>(),
            settings: app.wants::<dyn SettingsReader>(),
            snapshots: app.wants::<dyn ProviderSnapshots>(),
        };
        let built = OnceLock::new();
        let lazy = Lazy(Arc::new(move || {
            Arc::clone(built.get_or_init(|| needs.installs()))
        }));
        // Codex accounts whose login the server keeps run with this.
        let kept = lazy.clone();
        app.provides::<dyn Programs>(Arc::new(codex::Kept(Arc::new(move || {
            Arc::clone(&(kept.0)().0.codex)
        }))));
        let start = lazy.clone();
        app.unary("provider.install.start", move |request: RpcRequest| {
            let installs = start.clone();
            async move {
                let id = instance_of(&request.payload)?;
                (installs.0)().start(id).await
            }
        });
        let cancel = lazy.clone();
        app.unary("provider.install.cancel", move |request: RpcRequest| {
            let installs = cancel.clone();
            async move {
                let id = instance_of(&request.payload)?;
                let operation = request.payload["operationId"].as_str().unwrap_or_default();
                (installs.0)().cancel(id, operation).await
            }
        });
        let remove = lazy.clone();
        app.unary("provider.install.remove", move |request: RpcRequest| {
            let installs = remove.clone();
            async move {
                let id = instance_of(&request.payload)?;
                (installs.0)().remove(id).await
            }
        });
        app.stream("provider.install.subscribe", Subscribe(lazy.clone()));
        app.provides::<dyn AgentDownloads>(Arc::new(Download(lazy.clone())));
        let follows = lazy.clone();
        app.on_start(StartPhase::Background, move |stop| {
            let installs = (follows.0)();
            async move {
                tokio::spawn(async move {
                    installs.load().await;
                    installs.follow(stop).await;
                });
                Ok(())
            }
        });
        app.on_stop(move || {
            let installs = (lazy.0)();
            async move {
                installs.close().await;
                Ok(())
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_variable_that_names_a_secret_is_taken_away() {
        let entry = json!({"driver": "codex", "environment": [
            {"name": "CODEX_HOME", "value": "", "sensitive": true,
             "secret": {"provider": "vault", "reference": "key"}},
            {"name": "PLAIN", "value": "kept", "sensitive": false},
        ]});
        let settings = serde_json::from_value(json!({"providerInstances": {"codex": entry}}));
        let instances = config::instances(&settings.unwrap());
        let codex = instances.iter().find(|one| one.id.as_str() == "codex");
        let mut env = Env::default();
        env.insert("CODEX_HOME".into(), "/the/servers".into());
        add_variables(&mut env, codex.unwrap());
        assert_eq!(var(&env, "CODEX_HOME"), None);
        assert_eq!(var(&env, "PLAIN"), Some("kept"));
    }
}
