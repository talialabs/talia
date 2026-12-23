//! A launch asked for again when the log has deleted its events: the receipt is
//! still there, the run's creation is not. Upstream sends the message again.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_app::{Feature, Need, Registry, ServerOptions, Want, assemble};
use talia_contracts::{
    ModelSelection, OrchestrationV2ProviderCapabilities as ProviderCapabilities, ProviderDriverKind,
};
use talia_kernel::testing::{CountingUuids, id};
use talia_kernel::{
    Cause, Dispatcher, Env, OrchestrationRegistry as _, ProjectFolders, WorktreeLaunches,
};
use talia_launch::names::BranchNames;
use talia_launch::{Launcher, Services};
use talia_log::{Log, LogFeature};
use talia_model::{ProjectId, ProviderInstanceId};
use talia_prims::ManualClock;
use talia_provider::{
    AdapterCatalog, AdapterError, OpenAdapterSession, OpenSession, ProviderAdapter,
    SelectionTransition,
};
use talia_store::{Options, StateDir, Store};

use crate::world::{lock, parse};

struct Folder(String);

#[async_trait]
impl ProjectFolders for Folder {
    async fn workspace_root(&self, _project_id: &ProjectId) -> Result<Option<String>, Cause> {
        Ok(Some(self.0.clone()))
    }
}

/// Claude, which is never started.
struct Claude(ProviderInstanceId, ProviderDriverKind);

#[async_trait]
impl ProviderAdapter for Claude {
    fn instance_id(&self) -> &ProviderInstanceId {
        &self.0
    }
    fn driver(&self) -> &ProviderDriverKind {
        &self.1
    }
    async fn capabilities(&self) -> Result<ProviderCapabilities, AdapterError> {
        let recorded = include_str!("../../../talia-sessions/tests/upstream/capabilities.json");
        Ok(serde_json::from_str(recorded).unwrap())
    }
    async fn plan_selection_transition(
        &self,
        _current: &ModelSelection,
        _target: &ModelSelection,
        _session: &ProviderCapabilities,
    ) -> Result<SelectionTransition, AdapterError> {
        Ok(SelectionTransition::ApplyOnNextTurn)
    }
    async fn open_session(&self, _input: OpenSession) -> Result<OpenAdapterSession, AdapterError> {
        unreachable!("nothing here opens a session")
    }
}

struct Catalog;

#[async_trait]
impl AdapterCatalog for Catalog {
    async fn get(&self, instance: &ProviderInstanceId) -> Option<Arc<dyn ProviderAdapter>> {
        Some(Arc::new(Claude(instance.clone(), id("claudeAgent"))))
    }
    async fn list(&self) -> Vec<ProviderInstanceId> {
        vec![id("claudeAgent")]
    }
}

/// What a test puts in the place of the worktrees and of the model that names
/// branches.
#[derive(Default)]
pub(crate) struct Fakes {
    pub worktrees: Option<Arc<dyn WorktreeLaunches>>,
    pub names: Option<Arc<dyn BranchNames>>,
}

/// The real log, reads and engine.
struct Stack {
    folder: String,
    store: Arc<Store>,
    clock: ManualClock,
    fakes: Fakes,
    launcher: Mutex<Option<Launcher>>,
    dispatcher: Mutex<Option<Need<dyn Dispatcher>>>,
}

impl Feature for Stack {
    fn name(&self) -> &'static str {
        "stack"
    }

    fn register(&self, app: &mut Registry) {
        app.provides::<Store>(Arc::clone(&self.store));
        app.provides::<Env>(Arc::new(env(&self.clock)));
        app.provides::<dyn AdapterCatalog>(Arc::new(Catalog));
        LogFeature.register(app);
        talia_reads::ReadsFeature.register(app);
        talia_fold::Fold.register(app);
        talia_engine::EngineFeature.register(app);
        talia_cmd_message::CmdMessage.register(app);
        talia_cmd_thread::CmdThread.register(app);
        let services = Services {
            dispatcher: app.needs(),
            sink: app.needs(),
            reads: app.needs(),
            env: app.needs(),
            options: Need::ready(Arc::new(ServerOptions {
                host: None,
                port: 0,
                base_dir: self.folder.clone().into(),
                state_dir: self.folder.clone().into(),
                cwd: self.folder.clone().into(),
                static_dir: None,
                no_browser: true,
                auto_bootstrap_project_from_cwd: false,
            })),
            projects: Want::ready(Arc::new(Folder(self.folder.clone()))),
            settings: Want::absent(),
            policy: Want::absent(),
            scopes: Want::absent(),
            worktrees: self
                .fakes
                .worktrees
                .clone()
                .map_or_else(Want::absent, Want::ready),
            names: self
                .fakes
                .names
                .clone()
                .map_or_else(Want::absent, Want::ready),
        };
        *lock(&self.dispatcher) = Some(app.needs());
        let handler = talia_launch::PreparedRuns::handler(services.clone());
        app.command("prepared-run.progress", handler.clone());
        app.command("prepared-run.release", handler.clone());
        app.command("prepared-run.fail", handler.clone());
        app.command("prepared-run.retry", handler);
        *lock(&self.launcher) = Some(Launcher::new(services));
    }
}

fn env(clock: &ManualClock) -> Env {
    Env {
        clock: Arc::new(clock.clone()),
        uuids: Arc::new(CountingUuids::default()),
    }
}

pub(crate) struct Server {
    pub store: Store,
    clock: ManualClock,
    pub launcher: Launcher,
    pub dispatcher: Need<dyn Dispatcher>,
    log: Log,
    _directory: tempfile::TempDir,
}

impl Server {
    async fn new() -> Self {
        Self::with(Fakes::default()).await
    }

    pub(crate) async fn with(fakes: Fakes) -> Self {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Options::new(StateDir::new(directory.path())));
        let store = store.await.unwrap();
        let clock = ManualClock::at(1_769_904_000_000);
        let stack = Stack {
            folder: directory.path().to_str().unwrap().to_owned(),
            store: Arc::new(store.clone()),
            clock: clock.clone(),
            fakes,
            launcher: Mutex::default(),
            dispatcher: Mutex::default(),
        };
        assemble(&[&stack]).unwrap();
        let launcher = lock(&stack.launcher).take().unwrap();
        let dispatcher = lock(&stack.dispatcher).take().unwrap();
        Self {
            dispatcher,
            log: Log::new(store.clone(), env(&clock)),
            store,
            clock,
            launcher,
            _directory: directory,
        }
    }

    pub(crate) async fn launch(&self, launch: &Value) -> Value {
        let answer = self.launcher.launch(parse(launch)).await.unwrap();
        self.launcher.settled().await;
        answer
    }

    async fn count(&self, of: &'static str) -> i64 {
        let read = self.store.read(move |conn| {
            let sql = format!("SELECT count(*) FROM {of}");
            Ok::<_, talia_store::Error>(conn.query_row(&sql, [], |row| row.get(0))?)
        });
        read.await.unwrap()
    }

    /// Deletes what is old after two days.
    async fn prune(&self) {
        self.log.prune().await.unwrap();
        let days = Duration::from_secs(2 * 24 * 3600);
        self.clock.advance(days).await;
        self.log.prune().await.unwrap();
        assert_eq!(self.count(BEGUN).await, 0, "the runs' events are deleted");
    }
}

const RUNS: &str = "orchestration_v2_projection_runs";
const BEGUN: &str = "orchestration_events WHERE event_type = 'run.created'";

pub(crate) fn launch(command: &str, message: Value) -> Value {
    json!({
        "commandId": command,
        "projectId": "project:p",
        "title": "Say hello",
        "modelSelection": { "instanceId": "claudeAgent", "model": "claude-sonnet-5-5" },
        "runtimeMode": "full-access",
        "interactionMode": "default",
        "workspaceStrategy": { "type": "root" },
        "threadId": "thread:web",
        "initialMessage": message,
    })
}

#[tokio::test]
async fn the_message_of_a_new_thread_is_sent_once() {
    let named = json!({ "messageId": "message:1", "text": "Hello", "attachments": [] });
    let unnamed = json!({ "text": "Hello", "attachments": [] });
    for message in [named, unnamed] {
        let server = Server::new().await;
        let launch = launch("command:1", message);
        server.launch(&launch).await;
        assert_eq!(server.count(RUNS).await, 1);
        server.prune().await;
        let again = server.launch(&launch).await;
        assert_eq!(again["threadId"], "thread:web");
        assert_eq!(again["projection"]["runs"].as_array().unwrap().len(), 1);
        assert_eq!(server.count(RUNS).await, 1);
        assert_eq!(server.count(BEGUN).await, 0);
    }
}

#[tokio::test]
async fn the_message_of_a_reused_thread_is_sent_once() {
    let server = Server::new().await;
    server.launch(&launch("command:1", Value::Null)).await;
    assert_eq!(server.count(RUNS).await, 0);
    let message = json!({ "messageId": "message:1", "text": "Hello", "attachments": [] });
    let mut second = launch("command:2", message);
    second["reuseExistingThread"] = json!(true);
    server.launch(&second).await;
    assert_eq!(server.count(RUNS).await, 1);
    server.prune().await;
    let again = server.launch(&second).await;
    assert_eq!(again["resumed"], true);
    assert_eq!(server.count(RUNS).await, 1);
    assert_eq!(server.count(BEGUN).await, 0);
}
