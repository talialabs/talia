//! What the server knows about its machine while it runs: what the clients are
//! doing, which modes a provider will not run in, and the local servers a
//! client can open or stop.
//!
//! talia sends none of this anywhere: upstream's usage analytics
//! (`telemetry/AnalyticsService.ts`) is left out.

mod activity;
mod limits;
mod procfs;
mod servers;

use std::sync::{Arc, Mutex, PoisonError};

use serde_json::{Value, json};
use talia_app::{Feature, Need, Registry, RpcError, RpcRequest};
use talia_contracts_rpc::ClientActivityReportInput;
use talia_kernel::{Env, SettingsReader};

use activity::{Leases, Policy};
pub use limits::ClaudePlaces;
pub use procfs::Procfs;
pub use servers::{GroupSignal, Machine, SignalGroup};
use servers::{LocalServers, Subscribe};

fn die(error: impl std::fmt::Display) -> RpcError {
    RpcError::Die(error.to_string())
}

/// `server.getProviderRuntimeModeLimits`.
async fn mode_limits(
    settings: &Need<dyn SettingsReader>,
    places: Arc<ClaudePlaces>,
    request: RpcRequest,
) -> Result<Value, RpcError> {
    let field = |name: &str| {
        let value = request.payload.get(name).and_then(Value::as_str);
        value
            .map(str::to_owned)
            .ok_or_else(|| die(format!("no {name}")))
    };
    let (instance, cwd) = (field("instanceId")?, field("cwd")?);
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
        let env: Need<Env> = app.needs();
        let settings: Need<dyn SettingsReader> = app.needs();
        let leases = Arc::new(Leases::default());
        let policy = Policy {
            leases: Arc::clone(&leases),
            env: env.clone(),
            settings: settings.clone(),
        };
        let servers = LocalServers::new(env.clone(), app.wants(), policy, machine);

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
        app.unary("server.getProviderRuntimeModeLimits", move |request| {
            let (settings, claude) = (settings.clone(), Arc::clone(&claude));
            async move { mode_limits(&settings, claude, request).await }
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
