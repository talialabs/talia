//! What the server knows about its machine while it runs: what the clients are
//! doing, which modes a provider will not run in, and the local servers a
//! client can open or stop. Also the model APIs set up to write texts.
//!
//! talia sends none of this anywhere: upstream's usage analytics
//! (`telemetry/AnalyticsService.ts`) is left out.

mod activity;
mod generators;
mod http;
mod limits;
mod monitor;
mod npm;
mod otlp;
mod procfs;
mod servers;
mod signal;

use std::sync::{Arc, Mutex, PoisonError};

use serde_json::{Value, json};
use talia_app::{
    EnvironmentCapabilities, Feature, Need, Phase, Registry, RpcError, RpcRequest, Want,
};
use talia_contracts_rpc::{ClientActivityReportInput, OtlpEndpointCheckInput};
use talia_kernel::{
    AgentServers, BackgroundWork, Env, Exporting, ModelApis, SecretReader, SettingsReader,
    WorktreeRestore,
};

use activity::{Leases, Policy};
use generators::{Generators, Writing};
pub use limits::ClaudePlaces;
use monitor::{Monitor, ProcSampler};
pub use monitor::{RawProcess, Reading, Sampler, SystemSampler};
use npm::Releases;
pub use procfs::Procfs;
pub use servers::{GroupSignal, Machine, SignalGroup};
use servers::{LocalServers, Subscribe};
pub use signal::SignalProcess;

fn die(error: impl std::fmt::Display) -> RpcError {
    RpcError::Die(error.to_string())
}

/// `server.getProviderRuntimeModeLimits`.
async fn mode_limits(
    settings: &Need<dyn SettingsReader>,
    places: Arc<ClaudePlaces>,
    worktrees: &Want<dyn WorktreeRestore>,
    request: RpcRequest,
) -> Result<Value, RpcError> {
    let field = |name: &str| {
        let value = request.payload.get(name).and_then(Value::as_str);
        value
            .map(str::to_owned)
            .ok_or_else(|| die(format!("no {name}")))
    };
    let (instance, mut cwd) = (field("instanceId")?, field("cwd")?);
    // A thread's worktree that is gone is read as its project's folder.
    if let Some(worktrees) = worktrees.get() {
        cwd = worktrees.scan_directory(&cwd).await;
    }
    let settings = settings.get().current();
    let read = move || limits::read(&places, &settings, &instance, &cwd);
    tokio::task::spawn_blocking(read).await.map_err(die)
}

/// `preview.stopLocalServer`.
async fn stop(servers: &LocalServers, request: RpcRequest) -> Result<Value, RpcError> {
    let number = |name: &str| request.payload.get(name).and_then(Value::as_u64);
    let pid = number("pid").and_then(|pid| u32::try_from(pid).ok());
    let port = number("port").and_then(|port| u16::try_from(port).ok());
    let stopped = match pid.zip(port) {
        Some((pid, port)) => servers.stop(pid, port).await,
        // No process has such a number.
        None => Err(servers::StopRefusal::NotFound),
    };
    stopped.map(|()| Value::Null).map_err(|refusal| {
        RpcError::Fail(json!({
            "_tag": "PreviewStopLocalServerError",
            "reason": refusal.reason(),
        }))
    })
}

/// The four calls of the resource monitor.
fn register_monitor(app: &mut Registry, monitor: &Arc<Monitor>) {
    app.stream(
        "subscribeResourceTelemetry",
        monitor::Subscribe(Arc::clone(monitor)),
    );
    let history = Arc::clone(monitor);
    app.unary("server.getResourceTelemetryHistory", move |request| {
        let monitor = Arc::clone(&history);
        async move { monitor.history(request).await }
    });
    let history = Arc::clone(monitor);
    app.unary("server.getProcessResourceHistory", move |request| {
        let monitor = Arc::clone(&history);
        async move { monitor.process_history(request).await }
    });
    let monitor = Arc::clone(monitor);
    app.unary("server.retryResourceTelemetry", move |_| {
        let monitor = Arc::clone(&monitor);
        async move { monitor.retry() }
    });
}

fn register_signal(app: &mut Registry, monitor: &Arc<Monitor>, send: SignalProcess) {
    let monitor = Arc::clone(monitor);
    app.unary("server.signalProcess", move |request| {
        let (monitor, send) = (Arc::clone(&monitor), Arc::clone(&send));
        async move { signal::call(&monitor, &send, request).await }
    });
}

/// `server.getNpmRelease` and `server.checkOtlpEndpoint`.
fn register_checks(
    app: &mut Registry,
    env: &Need<Env>,
    settings: &Need<dyn SettingsReader>,
    exporting: Want<dyn Exporting>,
    releases: Releases,
) {
    let (releases, clock) = (Arc::new(releases), env.clone());
    app.unary("server.getNpmRelease", move |request: RpcRequest| {
        let (releases, env) = (Arc::clone(&releases), clock.clone());
        async move {
            let spec = request.payload.get("spec").and_then(Value::as_str);
            releases
                .get(env.get().clock.as_ref(), spec.unwrap_or_default())
                .await
        }
    });
    let (env, settings) = (env.clone(), settings.clone());
    app.unary("server.checkOtlpEndpoint", move |request: RpcRequest| {
        let (env, settings) = (env.clone(), settings.clone());
        let exporting = exporting.clone();
        async move {
            let input: OtlpEndpointCheckInput =
                serde_json::from_value(request.payload).map_err(die)?;
            let settings = settings.get().current();
            let running = exporting
                .get()
                .map(|exporting| exporting.signal(otlp::name(input.signal)));
            let clock = env.get().clock.as_ref();
            Ok(otlp::check(clock, &settings, running, input).await)
        }
    });
}

/// `server.listTextGeneratorModels`.
fn register_generators(app: &mut Registry, env: &Need<Env>, settings: &Need<dyn SettingsReader>) {
    let secrets = app.wants::<dyn SecretReader>();
    app.provides::<dyn ModelApis>(Arc::new(Writing {
        env: env.clone(),
        settings: settings.clone(),
        secrets: secrets.clone(),
    }));
    let generators = Arc::new(Generators::default());
    let (env, settings) = (env.clone(), settings.clone());
    app.unary(
        "server.listTextGeneratorModels",
        move |request: RpcRequest| {
            let (generators, env) = (Arc::clone(&generators), env.clone());
            let (settings, secrets) = (settings.clone(), secrets.clone());
            async move {
                let input = serde_json::from_value(request.payload).map_err(die)?;
                let settings = settings.get().current();
                let clock = Arc::clone(&env.get().clock);
                generators
                    .list(
                        clock.as_ref(),
                        &settings,
                        secrets.get().map(Arc::as_ref),
                        input,
                    )
                    .await
                    .map_err(|detail| {
                        RpcError::Fail(json!({"_tag": "TextGeneratorError", "detail": detail}))
                    })
            }
        },
    );
}

/// The machine the server runs on, as this feature looks at it.
pub struct TelemetryFeature {
    parts: Mutex<Option<(Machine, ClaudePlaces)>>,
}

impl Default for TelemetryFeature {
    fn default() -> Self {
        Self::new(Machine::current(), ClaudePlaces::current())
    }
}

impl TelemetryFeature {
    pub fn new(machine: Machine, claude: ClaudePlaces) -> Self {
        Self {
            parts: Mutex::new(Some((machine, claude))),
        }
    }
}

impl Feature for TelemetryFeature {
    fn name(&self) -> &'static str {
        "telemetry"
    }

    fn register(&self, app: &mut Registry) {
        let parts = self
            .parts
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        let Some((machine, claude)) = parts else {
            return;
        };
        // What shows the app's button to stop a found server; upstream offers
        // it everywhere but on Windows.
        if !cfg!(windows) {
            app.slot::<EnvironmentCapabilities>()
                .announce(&["localServerStop"]);
        }
        app.slot::<EnvironmentCapabilities>()
            .announce(&["npmReleaseLookup", "otlpEndpointCheck"]);
        let env: Need<Env> = app.needs();
        let settings: Need<dyn SettingsReader> = app.needs();
        let leases = Arc::new(Leases::default());
        let policy = Policy {
            leases: Arc::clone(&leases),
            env: env.clone(),
            settings: settings.clone(),
        };
        app.provides::<dyn BackgroundWork>(Arc::new(policy.clone()));
        let mut sampler: Box<dyn Sampler> = match machine.linux {
            true => Box::new(ProcSampler::new(machine.proc.clone())),
            false => Box::new(SystemSampler::default()),
        };
        // As upstream's sidecar does when it is set up: the first reading shown
        // has an average since now. One that fails is told by that reading.
        let _ = sampler.read(machine.server_pid);
        let monitor = Monitor::new(env.clone(), machine.server_pid, sampler);
        register_monitor(app, &monitor);
        let grouped = Arc::clone(&monitor);
        app.on_start(Phase::Background, move |stop| {
            tokio::spawn(monitor::export_groups_until(Arc::clone(&grouped), stop));
            async { Ok(()) }
        });
        register_signal(app, &monitor, Arc::clone(&machine.signal_process));
        let releases = Releases::new(machine.programs.clone(), machine.registry.clone());
        let exporting = app.wants();
        register_checks(app, &env, &settings, exporting, releases);
        register_generators(app, &env, &settings);
        let (terminals, stops) = (app.wants(), app.wants());
        let servers = LocalServers::new(env.clone(), terminals, stops, policy, machine);
        // A session that ends would take the servers of its agent with it.
        app.provides::<dyn AgentServers>(servers.clone());

        let gone = Arc::clone(&leases);
        app.on_socket_closed(move |session| gone.remove(&session.session_id, &session.client_id));
        app.unary("server.reportClientActivity", move |request: RpcRequest| {
            let (leases, env) = (Arc::clone(&leases), env.clone());
            async move {
                let input: ClientActivityReportInput =
                    serde_json::from_value(request.payload).map_err(die)?;
                let session = &request.session;
                let now = env.get().clock.now_millis();
                leases.report(&session.session_id, &session.client_id, &input, now);
                Ok(Value::Null)
            }
        });
        let claude = Arc::new(claude);
        let worktrees = app.wants::<dyn WorktreeRestore>();
        app.unary("server.getProviderRuntimeModeLimits", move |request| {
            let (settings, claude) = (settings.clone(), Arc::clone(&claude));
            let worktrees = worktrees.clone();
            async move { mode_limits(&settings, claude, &worktrees, request).await }
        });
        app.stream(
            "subscribeDiscoveredLocalServers",
            Subscribe(Arc::clone(&servers)),
        );
        app.unary("preview.stopLocalServer", move |request| {
            let servers = Arc::clone(&servers);
            async move { stop(&servers, request).await }
        });
    }
}
