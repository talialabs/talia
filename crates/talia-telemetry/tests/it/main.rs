//! The feature as the server assembles it, against what upstream's server
//! answered to the same calls (`tests/oracle/calls.mjs`).

mod calls;
mod generators;
mod monitor;
#[cfg(unix)]
mod npm;
mod otlp;
#[cfg(target_os = "linux")]
mod servers;
mod signal;
mod web;
mod writing;

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use anyhow::{Context as _, Result, anyhow};
use serde_json::{Value, json};
use talia_app::{
    App, ClientSession, Feature, Registry, RpcError, RpcRequest, RpcSink, SinkClosed, Want,
    assemble,
};
use talia_contracts::ServerSettings;
use talia_kernel::testing::CountingUuids;
use talia_kernel::{
    AgentServers, Cause, CommandStops, Env, Exporting, RunningShell, SettingsReader, SignalExport,
    TerminalActivity, WorktreeRestore,
};
use talia_prims::ManualClock;
use talia_telemetry::{ClaudePlaces, Machine, TelemetryFeature};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

/// 2026-01-02T03:04:05.000Z
const NOW: i64 = 1_767_323_045_000;

fn recorded() -> Value {
    serde_json::from_str(include_str!("../fixtures/calls.json")).expect("the recording is JSON")
}

#[derive(Default)]
struct Shells(Mutex<Vec<RunningShell>>);

#[async_trait::async_trait]
impl TerminalActivity for Shells {
    async fn has_active_subprocess(&self, _: &talia_contracts::ThreadId) -> bool {
        false
    }

    fn running_shells(&self) -> Vec<RunningShell> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

struct Settings(Arc<ServerSettings>);

impl SettingsReader for Settings {
    fn current(&self) -> Arc<ServerSettings> {
        Arc::clone(&self.0)
    }
}

/// The worktrees of threads: `removed-worktree` is gone, and `project` is where
/// its thread's project is.
struct Worktrees(PathBuf);

#[async_trait::async_trait]
impl WorktreeRestore for Worktrees {
    async fn removed(&self, _: &talia_model::Thread) -> Option<String> {
        None
    }

    async fn restore(&self, _: &talia_model::Thread) -> Result<(), Cause> {
        Ok(())
    }

    async fn set_up(&self, _: &talia_model::Thread) -> Result<bool, Cause> {
        Ok(false)
    }

    async fn scan_directory(&self, cwd: &str) -> String {
        if std::path::Path::new(cwd) == self.0.join("removed-worktree") {
            return self.0.join("project").to_string_lossy().into_owned();
        }
        cwd.to_owned()
    }
}

/// What an agent is told about its commands.
#[derive(Default)]
struct Told(Mutex<Vec<String>>);

impl Told {
    fn take(&self) -> Vec<String> {
        std::mem::take(&mut self.0.lock().unwrap_or_else(PoisonError::into_inner))
    }

    fn note(&self, what: String) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(what);
    }
}

impl CommandStops for Told {
    fn variable(&self) -> &'static str {
        "CODEX_TOOL_CALL_ID"
    }

    fn stopping(&self, command: &str) {
        self.note(format!("stopping {command}"));
    }

    fn abandoned(&self, command: &str) {
        self.note(format!("abandoned {command}"));
    }
}

/// What a case says the server exports.
struct Running(Value);

impl Exporting for Running {
    fn signal(&self, signal: &str) -> SignalExport {
        let headers = self.0["headers"].as_object();
        let text = |value: &Value| value.as_str().map(str::to_owned);
        SignalExport {
            url: text(&self.0["urls"][signal]),
            headers: headers
                .into_iter()
                .flatten()
                .filter_map(|(name, value)| Some((name.clone(), text(value)?)))
                .collect(),
            protobuf: self.0["protocol"] == "http/protobuf",
        }
    }
}

/// What the rest of the server provides.
struct Around {
    running: Value,
    worktrees: PathBuf,
    clock: ManualClock,
    settings: Arc<ServerSettings>,
    shells: Arc<Shells>,
    told: Arc<Told>,
    /// What the sessions ask before they end.
    agents: OnceLock<Want<dyn AgentServers>>,
}

impl Feature for Around {
    fn name(&self) -> &'static str {
        "around"
    }

    fn register(&self, app: &mut Registry) {
        app.provides::<Env>(Arc::new(Env {
            clock: Arc::new(self.clock.clone()),
            uuids: Arc::new(CountingUuids::default()),
        }));
        app.provides::<dyn SettingsReader>(Arc::new(Settings(Arc::clone(&self.settings))));
        app.provides::<dyn TerminalActivity>(Arc::clone(&self.shells) as _);
        app.provides::<dyn WorktreeRestore>(Arc::new(Worktrees(self.worktrees.clone())));
        app.provides::<dyn CommandStops>(Arc::clone(&self.told) as _);
        if !self.running.is_null() {
            app.provides::<dyn Exporting>(Arc::new(Running(self.running.clone())));
        }
        let _ = self.agents.set(app.wants::<dyn AgentServers>());
    }
}

struct Server {
    agents: Arc<dyn AgentServers>,
    _home: tempfile::TempDir,
    root: PathBuf,
    clock: ManualClock,
    shells: Arc<Shells>,
    told: Arc<Told>,
    app: App,
}

impl Server {
    /// The feature over `machine`, with the recorded files and accounts.
    fn new(machine: Machine) -> Result<Self> {
        Self::with_settings(machine, json!({}))
    }

    /// The same, with these settings besides.
    fn with_settings(machine: Machine, more: Value) -> Result<Self> {
        Self::exporting(machine, more, Value::Null)
    }

    /// The same, in a server that exports `running`.
    fn exporting(machine: Machine, more: Value, running: Value) -> Result<Self> {
        let home = tempfile::tempdir()?;
        let root = home.path().canonicalize()?;
        let recorded = recorded();
        for (name, text) in recorded["files"].as_object().context("no files")? {
            let file = root.join(name);
            std::fs::create_dir_all(file.parent().context("no folder")?)?;
            std::fs::write(file, text.as_str().context("no text")?)?;
        }
        std::fs::create_dir_all(root.join("plain"))?;
        let instances = recorded["instances"].to_string();
        let instances: Value =
            serde_json::from_str(&instances.replace("{root}", &root.to_string_lossy()))?;
        let mut settings = json!({ "providerInstances": instances });
        for (key, value) in more.as_object().context("not settings")? {
            settings[key] = value.clone();
        }
        let settings = serde_json::from_value(settings)?;
        let clock = ManualClock::at(NOW);
        let shells = Arc::new(Shells::default());
        let told = Arc::new(Told::default());
        let around = Around {
            running,
            worktrees: root.clone(),
            told: Arc::clone(&told),
            clock: clock.clone(),
            settings: Arc::new(settings),
            shells: Arc::clone(&shells),
            agents: OnceLock::new(),
        };
        let claude = ClaudePlaces {
            home: root.join("home"),
            env: BTreeMap::new(),
            managed: root.join("managed"),
        };
        let feature = TelemetryFeature::new(machine, claude);
        let app = assemble(&[&around, &feature]).map_err(|error| anyhow!("{error}"))?;
        let agents = around.agents.get().and_then(Want::get).cloned();
        let agents = agents.context("nobody says which agents have servers")?;
        Ok(Self {
            agents,
            _home: home,
            root,
            clock,
            shells,
            told,
            app,
        })
    }

    async fn call(&self, method: &str, payload: Value) -> Result<Value, RpcError> {
        let mut request = RpcRequest::local(method, payload);
        request.session = Arc::new(ClientSession {
            session_id: "session".to_owned(),
            client_id: "socket".to_owned(),
            ..ClientSession::default()
        });
        self.app.rpc.call(request).await
    }

    /// The report a focused browser tab sends.
    async fn look(&self) -> Result<Value, RpcError> {
        let report = json!({
            "clientId": "tab", "clientKind": "web", "visible": true, "focused": true,
            "recentlyInteracted": true, "scopes": [{ "type": "server-config" }],
            "observedAt": "2026-01-02T03:04:05.000Z",
        });
        self.call("server.reportClientActivity", report).await
    }
}

struct Sink(mpsc::UnboundedSender<Value>);

#[async_trait::async_trait]
impl RpcSink for Sink {
    async fn send(&mut self, items: Vec<Value>) -> Result<(), SinkClosed> {
        for item in items {
            self.0.send(item).map_err(|_| SinkClosed)?;
        }
        Ok(())
    }
}

struct Subscription {
    items: mpsc::UnboundedReceiver<Value>,
    stop: CancellationToken,
    running: JoinHandle<Result<(), RpcError>>,
}

impl Subscription {
    fn new(server: &Server, method: &str, payload: Value) -> Self {
        let request = RpcRequest::local(method, payload);
        let stop = request.cancelled.clone();
        let (sender, items) = mpsc::unbounded_channel();
        let rpc = server.app.rpc.clone();
        let running = tokio::spawn(async move { rpc.stream(request, &mut Sink(sender)).await });
        Self {
            items,
            stop,
            running,
        }
    }

    async fn next(&mut self) -> Result<Value> {
        self.items.recv().await.context("the stream ended")
    }

    async fn end(self) -> Result<()> {
        self.stop.cancel();
        assert_eq!(self.running.await?, Err(RpcError::Interrupted));
        Ok(())
    }
}
