//! `provider.install.start`, `.subscribe`, `.cancel` and `.remove`: which
//! installer an instance has, and what the clients are told.

use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_antigravity::managed::{self, Runtimes};
use talia_app::{
    Feature, Need, Phase as StartPhase, Registry, RpcError, RpcRequest, RpcSink, ServerOptions,
    Streaming, Want,
};
use talia_claude::launch::expand_home;
use talia_claude::settings::{set, var};
use talia_claude_cli::executable::find_on_path;
use talia_claude_cli::options::process_env;
use talia_kernel::{Env, ProviderSnapshots, SettingsReader};
use talia_providers::config::{self, Instance};
use tokio::sync::broadcast::error::RecvError;
use tokio_util::sync::CancellationToken;

use crate::antigravity::{Installer, Limits, Setup};
use crate::release::Source;
use crate::state::{InstallState, Phase};

const ANTIGRAVITY: &str = "antigravity";
const CODEX: &str = "codex";

/// A release server on this machine in place of Google's, for tests of the
/// whole server. Any address that is not of this machine is ignored.
const RELEASES: &str = "TALIA_ANTIGRAVITY_RELEASES";

const UNAVAILABLE: &str = "Installation is not available for this provider instance.";
const NOT_REMOVED: &str =
    "Could not remove the managed Antigravity runtime. Check for open processes and try again.";
const CUSTOM: &str = "This instance uses a custom executable. Clear its binary path to manage installation in T3 Code.";

/// What installs an instance's program.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Route {
    Antigravity,
    /// An agent whose installation talia does not do yet.
    Unbuilt(&'static str),
}

pub struct Installs {
    antigravity: Arc<Installer>,
    settings: Option<Arc<dyn SettingsReader>>,
    snapshots: Option<Arc<dyn ProviderSnapshots>>,
}

/// The `binaryPath` of an instance, if it is set.
fn binary(instance: &Instance) -> Option<&str> {
    let path = instance.config("binaryPath")?.as_str()?.trim();
    (!path.is_empty()).then_some(path)
}

/// What an instance's `binaryPath` names: the path as written, with `~` taken
/// for its home, and where its own `PATH` finds it.
fn named_programs(instance: &Instance) -> Vec<PathBuf> {
    let Some(written) = binary(instance) else {
        return Vec::new();
    };
    let mut env = process_env();
    for variable in instance.entry.environment.iter().flatten() {
        set(&mut env, variable.name.as_str(), variable.value.as_str());
    }
    let home = var(&env, "HOME").filter(|home| !home.is_empty());
    let home = home.map_or_else(|| std::env::home_dir().unwrap_or_default(), PathBuf::from);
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

impl Installs {
    #[must_use]
    pub fn new(
        antigravity: Arc<Installer>,
        settings: Option<Arc<dyn SettingsReader>>,
        snapshots: Option<Arc<dyn ProviderSnapshots>>,
    ) -> Self {
        Self {
            antigravity,
            settings,
            snapshots,
        }
    }

    fn instances(&self) -> Vec<Instance> {
        let settings = match &self.settings {
            Some(settings) => settings.current(),
            None => Arc::new(config::default_settings()),
        };
        config::instances(&settings)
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
        let (route, usual) = match instance.driver() {
            ANTIGRAVITY => (Route::Antigravity, None),
            CODEX => (Route::Unbuilt(CODEX), Some("codex")),
            config::CLAUDE => (Route::Unbuilt(config::CLAUDE), Some("claude")),
            _ => return Err(unavailable()),
        };
        if refuses_custom && binary(instance).is_some_and(|it| Some(it) != usual) {
            return Err(failure(id, operation, CUSTOM));
        }
        Ok(route)
    }

    fn built(&self, id: &str, operation: &str, refuses_custom: bool) -> Result<(), RpcError> {
        match self.route(id, operation, refuses_custom)? {
            Route::Antigravity => Ok(()),
            Route::Unbuilt(_) => Err(failure(id, operation, UNAVAILABLE)),
        }
    }

    /// `provider.install.start`
    ///
    /// # Errors
    /// `ProviderSetupError` when there is nothing to install.
    pub async fn start(&self, id: &str) -> Result<Value, RpcError> {
        self.built(id, "install", true)?;
        let started = self.antigravity.start().await;
        started
            .map(|state| wire(&state))
            .map_err(|error| failure(id, error.operation, &error.detail))
    }

    /// `provider.install.cancel`
    ///
    /// # Errors
    /// `ProviderSetupError` when that is not the current operation.
    pub async fn cancel(&self, id: &str, operation: &str) -> Result<Value, RpcError> {
        self.built(id, "cancel-install", false)?;
        let cancelled = self.antigravity.cancel(operation).await;
        cancelled
            .map(|state| wire(&state))
            .map_err(|error| failure(id, error.operation, &error.detail))
    }

    /// `provider.install.remove`
    ///
    /// # Errors
    /// `ProviderSetupError` when it is in use or cannot be removed.
    pub async fn remove(self: &Arc<Self>, id: &str) -> Result<Value, RpcError> {
        self.built(id, "remove-install", true)?;
        // A program that an instance names keeps the runtime it lies in.
        let protected: Vec<PathBuf> = self.instances().iter().flat_map(named_programs).collect();
        // On its own task: a client that goes away does not leave it half done.
        let this = Arc::clone(self);
        let removal = tokio::spawn(async move {
            let removed = this.antigravity.remove(protected).await;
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
        self: &Arc<Self>,
        id: &str,
        sink: &mut dyn RpcSink,
        cancelled: &CancellationToken,
    ) -> Result<(), RpcError> {
        match self.route(id, "observe-install", false)? {
            Route::Unbuilt(driver) => {
                // As before anything was built: nothing is being installed.
                let idle = wire(&InstallState::idle(driver));
                if sink.send(vec![idle]).await.is_ok() {
                    cancelled.cancelled().await;
                }
            }
            Route::Antigravity => {
                // Watching is when the user can act on a newer release.
                if self.antigravity.checks_for_updates() {
                    let installer = Arc::clone(&self.antigravity);
                    tokio::spawn(async move { installer.refresh(false).await });
                }
                let (state, mut changes) = self.antigravity.watch();
                let mut next = Some(state);
                while let Some(state) = next {
                    if sink.send(vec![wire(&state)]).await.is_err() {
                        break;
                    }
                    let changed = tokio::select! {
                        changed = changes.recv() => changed,
                        () = cancelled.cancelled() => break,
                    };
                    next = match changed {
                        Ok(state) => Some(state),
                        Err(RecvError::Lagged(_)) => Some(self.antigravity.state()),
                        Err(RecvError::Closed) => None,
                    };
                }
            }
        }
        Ok(())
    }

    /// Looks at the instances again that run the managed runtime.
    async fn refresh_antigravity(&self, only_managed: bool) {
        let Some(snapshots) = &self.snapshots else {
            return;
        };
        for instance in self.instances() {
            let uses = instance.driver() == ANTIGRAVITY
                && (!only_managed || (instance.enabled() && binary(&instance).is_none()));
            if uses && let Ok(id) = instance.id.as_str().parse() {
                snapshots.refresh(&id).await;
            }
        }
    }

    /// Every install, one a client never watched too, is followed by a look at
    /// the instances that run it.
    pub async fn follow(self: Arc<Self>, stop: CancellationToken) {
        let (_, mut changes) = self.antigravity.watch();
        let mut checked = None;
        loop {
            let changed = tokio::select! {
                changed = changes.recv() => changed,
                () = stop.cancelled() => return,
            };
            let state = match changed {
                Ok(state) => state,
                Err(RecvError::Lagged(_)) => self.antigravity.state(),
                Err(RecvError::Closed) => return,
            };
            if state.phase == Phase::Succeeded
                && state.operation_id.is_some()
                && state.operation_id != checked
            {
                checked = state.operation_id;
                self.refresh_antigravity(true).await;
            }
        }
    }

    /// Reads what is installed, as the server starts.
    pub async fn load(&self) {
        self.antigravity.load().await;
    }

    /// Ends what still runs, as the server stops.
    pub async fn close(&self) {
        self.antigravity.close().await;
    }
}

struct Needs {
    env: Need<Env>,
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
        Arc::new(Installs::new(
            antigravity,
            settings,
            self.snapshots.get().cloned(),
        ))
    }
}

/// The service, once every feature has registered.
#[derive(Clone)]
struct Lazy(Arc<dyn Fn() -> Arc<Installs> + Send + Sync>);

struct Subscribe(Lazy);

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
            env: app.needs::<Env>(),
            options: app.needs::<ServerOptions>(),
            runtimes: app.wants::<Runtimes>(),
            settings: app.wants::<dyn SettingsReader>(),
            snapshots: app.wants::<dyn ProviderSnapshots>(),
        };
        let built = OnceLock::new();
        let lazy = Lazy(Arc::new(move || {
            Arc::clone(built.get_or_init(|| needs.installs()))
        }));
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
