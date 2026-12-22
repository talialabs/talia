//! The feature as the server assembles it, against what upstream's server
//! answered to the same calls (`tests/oracle/calls.mjs`).

mod calls;
#[cfg(target_os = "linux")]
mod servers;

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};

use anyhow::{Context as _, Result, anyhow};
use serde_json::{Value, json};
use talia_app::{App, ClientSession, Feature, Registry, RpcError, RpcRequest, assemble};
use talia_contracts::ServerSettings;
use talia_kernel::testing::CountingUuids;
use talia_kernel::{Env, RunningShell, SettingsReader, TerminalActivity};
use talia_prims::ManualClock;
use talia_telemetry::{ClaudePlaces, Machine, TelemetryFeature};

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

/// What the rest of the server provides.
struct Around {
    clock: ManualClock,
    settings: Arc<ServerSettings>,
    shells: Arc<Shells>,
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
    }
}

struct Server {
    _home: tempfile::TempDir,
    root: PathBuf,
    clock: ManualClock,
    shells: Arc<Shells>,
    app: App,
}

impl Server {
    /// The feature over `machine`, with the recorded files and accounts.
    fn new(machine: Machine) -> Result<Self> {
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
        let settings = serde_json::from_value(json!({ "providerInstances": instances }))?;
        let clock = ManualClock::at(NOW);
        let shells = Arc::new(Shells::default());
        let around = Around {
            clock: clock.clone(),
            settings: Arc::new(settings),
            shells: Arc::clone(&shells),
        };
        let claude = ClaudePlaces {
            home: root.join("home"),
            env: BTreeMap::new(),
            managed: root.join("managed"),
        };
        let feature = TelemetryFeature::new(machine, claude);
        let app = assemble(&[&around, &feature]).map_err(|error| anyhow!("{error}"))?;
        Ok(Self {
            _home: home,
            root,
            clock,
            shells,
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
