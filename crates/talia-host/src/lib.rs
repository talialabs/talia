//! What the app asks about the machine the server runs on.

mod agent_mcp;
mod export;
mod keep_awake;
mod limits;
mod load;
mod mac;
mod mounts;
mod pressure;
mod processes;
mod resources;
mod source;
mod stalls;
mod storage;
mod traces;
mod unbuilt;

use std::ffi::OsStr;
use std::path::PathBuf;
use std::sync::Arc;

use serde_json::json;
use talia_agent_scope::AgentScopes;
use talia_app::{
    ConfigParts, EnvironmentCapabilities, Feature, Phase, Registry, RpcError, RpcRequest,
    ServerOptions,
};
use talia_kernel::{Env, EventSink, HostMachine, SettingsReader};
use talia_store::Store;

/// The environment and home of the server's process, handed in so that tests
/// never touch the real ones.
#[derive(Clone, Debug)]
pub struct Machine {
    pub env: std::collections::BTreeMap<std::ffi::OsString, std::ffi::OsString>,
    pub home: PathBuf,
}

impl Machine {
    /// This process's.
    pub fn current() -> Self {
        Self::from_env(std::env::vars_os().collect())
    }

    pub fn from_env(
        env: std::collections::BTreeMap<std::ffi::OsString, std::ffi::OsString>,
    ) -> Self {
        let home = env
            .get(OsStr::new("HOME"))
            .filter(|home| !home.is_empty())
            .map(PathBuf::from)
            .or_else(std::env::home_dir)
            .unwrap_or_else(|| PathBuf::from("/"));
        Self { env, home }
    }

    fn var(&self, name: &str) -> Option<String> {
        let value = self.env.get(OsStr::new(name))?;
        value.to_str().map(str::to_owned)
    }
}

pub struct HostFeature(pub Machine);

pub use export::{BrowserRecords, Exports, check_export_environment};

impl Default for HostFeature {
    fn default() -> Self {
        Self(Machine::current())
    }
}

fn lost(error: tokio::task::JoinError) -> RpcError {
    RpcError::Die(error.to_string())
}

impl HostFeature {
    /// The machine does not sleep while agents work.
    fn keep_awake(&self, app: &mut Registry) {
        let Some(inhibitor) = keep_awake::Inhibitor::here() else {
            return;
        };
        let (settings, env) = (app.needs::<dyn SettingsReader>(), app.needs::<Env>());
        let (store, sink) = (app.needs::<Store>(), app.wants::<dyn EventSink>());
        let path = self.0.env.get(OsStr::new("PATH")).cloned();
        app.on_start(Phase::Background, move |stop| {
            // Without events there is no work to stay awake for.
            if let Some(sink) = sink.get() {
                let keeper = keep_awake::Keeper {
                    inhibitor: inhibitor.clone(),
                    settings: Arc::clone(settings.get()),
                    store: Store::clone(store.get()),
                    sink: Arc::clone(sink),
                    env: Env::clone(env.get()),
                    path: path.clone(),
                };
                tokio::spawn(keeper.run(stop));
            }
            std::future::ready(Ok(()))
        });
    }
}

impl Feature for HostFeature {
    fn name(&self) -> &'static str {
        "host"
    }

    fn register(&self, app: &mut Registry) {
        let settings = app.needs::<dyn SettingsReader>();
        let machine = Arc::new(self.0.clone());
        app.unary("tools.agentMcpServers", move |_: RpcRequest| {
            let (settings, machine) = (settings.clone(), Arc::clone(&machine));
            async move {
                let settings = settings.get().current();
                tokio::task::spawn_blocking(move || agent_mcp::list(&settings, &machine))
                    .await
                    .map_err(lost)
            }
        });

        let env = app.needs::<Env>();
        let processes = Arc::new(processes::Processes::below(std::process::id()));
        let clock = env.clone();
        app.unary("server.getProcessDiagnostics", move |_: RpcRequest| {
            let (processes, env) = (Arc::clone(&processes), clock.clone());
            async move {
                let env = env.get();
                let (now, read_at) = (env.clock.now_millis(), json!(env.now()));
                tokio::task::spawn_blocking(move || processes.read(now, read_at))
                    .await
                    .map_err(lost)
            }
        });

        let options = app.needs::<ServerOptions>();
        let agents = app.wants::<AgentScopes>();
        let resources = Arc::new(resources::Resources::new(agents));
        let monitor = pressure::monitor(
            self.0.var(pressure::ROOT),
            app.needs::<Env>(),
            options.clone(),
            app.wants::<AgentScopes>(),
        );
        app.slot::<ConfigParts>()
            .0
            .push(Arc::new(pressure::Events(monitor.clone())));
        let load = load::Load {
            resources: Arc::clone(&resources),
            options: options.clone(),
            env: app.needs::<Env>(),
            monitor,
        };
        app.provides::<dyn HostMachine>(Arc::new(load));
        let server = options.clone();
        app.unary("server.getHostResources", move |_: RpcRequest| {
            let (resources, env) = (Arc::clone(&resources), env.clone());
            let server = server.clone();
            async move {
                let base = server.get().base_dir.clone();
                resources.read(env.get().clock.as_ref(), base).await
            }
        });

        let (server, env) = (options.clone(), app.needs::<Env>());
        app.unary("server.getTraceDiagnostics", move |_: RpcRequest| {
            let (server, env) = (server.clone(), env.clone());
            async move {
                let logs = server.get().state_dir.join("logs");
                let read_at = json!(env.get().now());
                tokio::task::spawn_blocking(move || {
                    traces::read(&logs.join("server.trace.ndjson"), traces::FILES, read_at)
                })
                .await
                .map_err(lost)
            }
        });

        app.slot::<EnvironmentCapabilities>()
            .announce(&["databaseStorage", "hostPressure"]);
        let storage = storage::DatabaseStorage::new(app.needs::<Store>(), options.clone());
        app.stream("server.getDatabaseStorage", storage.clone());
        app.unary("server.reclaimDatabaseSpace", move |_: RpcRequest| {
            let storage = storage.clone();
            async move { storage.reclaim().await }
        });
        unbuilt::register(app);
        stalls::register(app);
        export::register(app, Arc::new(self.0.clone()));
        self.keep_awake(app);
    }
}
