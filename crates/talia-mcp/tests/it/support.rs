//! A server that has only this feature, with every tool of the catalogue.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use axum::body::Body;
use axum::handler::Handler as _;
use axum::http::{HeaderMap, Request, StatusCode};
use axum::routing::MethodRouter;
use serde_json::{Value, json};
use talia_app::{App, Feature, Need, Phase, Registry, RpcError, RpcRequest, ServerOptions};
use talia_auth::LinkSessions;
use talia_contracts::{
    ModelSelection, OrchestrationV2ProviderCapabilities as ProviderCapabilities, ProviderDriverKind,
};
use talia_kernel::testing::{CountingUuids, FakeReads, id};
use talia_kernel::{
    AgentFeedback, Cause, Env, FeedbackDraft, FeedbackRefusal, McpCredentials, McpLease, Reads,
    SettingsReader, SettingsWriter,
};
use talia_mcp::{AgentToolsFeature, DEFINITIONS, McpFeature, ToolCall, ToolError, add_tool};
use talia_model::{ProviderInstanceId, ServerSettings, Thread, ThreadId, ThreadRecords};
use talia_prims::{ManualClock, SeededRandom, UuidSource, Uuids};
use talia_provider::{
    AdapterCatalog, AdapterError, InstanceMetadata, McpSession, McpSessions, OpenAdapterSession,
    OpenSession, ProviderAdapter, SelectionTransition,
};
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

use crate::linked::Links;

pub const CLAUDE: &str = "claudeAgent";
pub const CODEX: &str = "codex";

pub fn fixture(name: &str) -> Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let text = std::fs::read_to_string(path.join(name)).expect("the file is part of the tests");
    serde_json::from_str(&text).expect("JSON")
}

/// What upstream was recorded to answer, as an agent of a thread here reads it.
/// Ids of themes stay, and what a report is about, which the agent wrote itself.
pub fn told(recorded: &Value) -> Value {
    const NO_WORDS: [&str; 4] = ["builtIn", "current", "subject", "themeId"];
    let mut told = recorded.clone();
    match &mut told {
        Value::Object(fields) => {
            let words = { fields.iter_mut() }.filter(|(key, _)| !NO_WORDS.contains(&key.as_str()));
            words.for_each(|(_, value)| *value = self::told(value));
        }
        Value::Array(values) => values
            .iter_mut()
            .for_each(|value| *value = self::told(value)),
        value => talia_agent_names::texts(value),
    }
    told
}

fn thread(id: &str, subagent: bool) -> Thread {
    const AT: &str = "1970-01-01T00:00:00.000Z";
    let relationship = subagent.then_some("subagent");
    let thread = json!({
        "createdBy": "user", "creationSource": "web", "id": id, "projectId": "project:1",
        "title": "A thread", "providerInstanceId": CLAUDE,
        "modelSelection": { "instanceId": CLAUDE, "model": "claude-opus-5" },
        "runtimeMode": "full-access", "interactionMode": "default", "branch": null,
        "worktreePath": null, "activeProviderThreadId": null,
        "lineage": {
            "parentThreadId": null, "relationshipToParent": relationship, "rootThreadId": id,
        },
        "forkedFrom": null, "createdAt": AT, "updatedAt": AT, "archivedAt": null,
        "settledOverride": null, "settledAt": null, "lastVisitedAt": null, "deletedAt": null,
    });
    serde_json::from_value(thread).expect("a thread")
}

/// Claude can wait for background work, Codex cannot.
struct Adapter {
    instance: ProviderInstanceId,
    driver: ProviderDriverKind,
}

#[async_trait]
impl ProviderAdapter for Adapter {
    fn instance_id(&self) -> &ProviderInstanceId {
        &self.instance
    }
    fn driver(&self) -> &ProviderDriverKind {
        &self.driver
    }
    async fn capabilities(&self) -> Result<ProviderCapabilities, AdapterError> {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../talia-sessions/tests/upstream/capabilities.json");
        let text = std::fs::read_to_string(path).expect("the file is part of the tests");
        let mut value: Value = serde_json::from_str(&text).expect("JSON");
        if self.instance.as_str() == CLAUDE {
            value["tools"]["supportsBackgroundWait"] = json!(true);
        }
        Ok(serde_json::from_value(value).expect("capabilities"))
    }
    async fn plan_selection_transition(
        &self,
        _current: &ModelSelection,
        _target: &ModelSelection,
        _session: &ProviderCapabilities,
    ) -> Result<SelectionTransition, AdapterError> {
        // As upstream's recorder's adapters say.
        Ok(SelectionTransition::ApplyOnNextTurn)
    }
    async fn open_session(&self, _input: OpenSession) -> Result<OpenAdapterSession, AdapterError> {
        unreachable!("nothing here opens a session")
    }
}

/// The provider instances there is an adapter for: Claude's, Codex's and
/// those a test adds, which speak Codex.
pub struct Catalog(Arc<Mutex<Vec<String>>>, Arc<Mutex<Vec<String>>>);

impl Catalog {
    fn driver(&self, instance: &str) -> Option<&'static str> {
        if instance == CLAUDE {
            return Some(CLAUDE);
        }
        let added = self.0.lock().unwrap();
        (instance == CODEX || added.iter().any(|one| one == instance)).then_some(CODEX)
    }
}

#[async_trait]
impl AdapterCatalog for Catalog {
    async fn get(&self, instance: &ProviderInstanceId) -> Option<Arc<dyn ProviderAdapter>> {
        let driver = self.driver(instance.as_str())?;
        Some(Arc::new(Adapter {
            instance: instance.clone(),
            driver: id(driver),
        }))
    }
    async fn metadata(&self, instance: &ProviderInstanceId) -> Option<InstanceMetadata> {
        let adapter = self.get(instance).await?;
        let off = self.1.lock().unwrap();
        Some(InstanceMetadata {
            driver: adapter.driver().clone(),
            continuation_key: adapter.continuation_key(),
            enabled: !off.iter().any(|one| one == instance.as_str()),
        })
    }
    async fn list(&self) -> Vec<ProviderInstanceId> {
        let added = self.0.lock().unwrap();
        let added = added.iter().map(|instance| id(instance));
        [id(CLAUDE), id(CODEX)].into_iter().chain(added).collect()
    }
}

pub struct Settings(Mutex<Value>, Mutex<Option<Arc<Gate>>>);

/// Holds up one change of the settings.
#[derive(Default)]
pub struct Gate {
    pub reached: Notify,
    pub open: Notify,
}

impl SettingsReader for Settings {
    fn current(&self) -> Arc<ServerSettings> {
        let value = self.0.lock().unwrap().clone();
        Arc::new(serde_json::from_value(value).expect("settings"))
    }
}

#[async_trait]
impl SettingsWriter for Settings {
    /// The patch, field by field; servers one by one, `null` removing one.
    async fn update(&self, patch: Value) -> Result<Arc<ServerSettings>, Cause> {
        let gate = self.1.lock().unwrap().take();
        if let Some(gate) = gate {
            gate.reached.notify_one();
            gate.open.notified().await;
        }
        let mut value = self.0.lock().unwrap();
        for (key, held) in patch.as_object().cloned().unwrap_or_default() {
            if key != "mcpServers" {
                value[key] = held;
                continue;
            }
            for (name, server) in held.as_object().cloned().unwrap_or_default() {
                match server {
                    Value::Null => {
                        let servers = value[&key].as_object_mut();
                        servers.map(|servers| servers.shift_remove(&name));
                    }
                    server => value[&key][name] = server,
                }
            }
        }
        drop(value);
        Ok(self.current())
    }
}

/// What the crate needs of the others, and the tools the recorder faked.
struct Surroundings {
    offered: bool,
    clock: ManualClock,
    settings: Arc<Settings>,
    needs: Mutex<Option<Needs>>,
    /// Without the fakes, for the crate's own tools.
    bare: bool,
    /// The threads come from a real store, not from the fakes here.
    stored: bool,
    /// `services` bring the settings.
    own_settings: bool,
    /// Ids shaped as the server's, for what reads them.
    real_ids: bool,
    state_dir: PathBuf,
    /// More instances with an adapter.
    adapters: Arc<Mutex<Vec<String>>>,
    /// Instances that are switched off.
    off: Arc<Mutex<Vec<String>>>,
    links: Arc<Links>,
}

struct Needs {
    credentials: Need<dyn McpCredentials>,
    sessions: Need<McpSessions>,
}

const THREADS: [(&str, bool); 4] = [
    ("thread-claude", false),
    ("thread-claude-browser-device", false),
    ("thread-codex", false),
    ("thread-claude-subagent", true),
];

async fn send_to_user(call: ToolCall) -> Result<talia_mcp::ToolOutput, ToolError> {
    let sent = &call.arguments["message"];
    Ok(json!({
        "sentMessage": sent, "message": "Shown to the user. Don't repeat it.",
    })
    .into())
}

async fn background_wait(call: ToolCall) -> Result<talia_mcp::ToolOutput, ToolError> {
    let ids: Vec<String> =
        serde_json::from_value(call.arguments["taskIds"].clone()).expect("the schema says so");
    let (matched, unmatched): (Vec<_>, Vec<_>) =
        ids.into_iter().partition(|id| id.starts_with("known-"));
    if matched.is_empty() {
        let recorded = &fixture("wire/tool-failures.json")["exchanges"][1];
        let text = &recorded["response"]["body"]["result"]["content"][0]["text"];
        let error: Value = serde_json::from_str(text.as_str().unwrap()).unwrap();
        let message = error["message"].as_str().unwrap();
        return Err(ToolError::orchestrator("task_not_found", message));
    }
    Ok(json!({ "matched": matched, "unmatched": unmatched }).into())
}

/// Stands for `talia-feedback`: whether agents are offered reports.
struct Feedback(bool);

#[async_trait]
impl AgentFeedback for Feedback {
    fn offered(&self) -> bool {
        self.0
    }

    async fn submit(&self, _: FeedbackDraft) -> Result<Value, FeedbackRefusal> {
        unreachable!("the listed tools are fakes")
    }
}

impl Feature for Surroundings {
    fn name(&self) -> &'static str {
        "surroundings"
    }
    fn register(&self, app: &mut Registry) {
        let uuids: Arc<dyn UuidSource> = if self.real_ids {
            let random = Arc::new(SeededRandom::from_number(2));
            Arc::new(Uuids::new(random, Arc::new(self.clock.clone())))
        } else {
            Arc::new(CountingUuids::default())
        };
        app.provides::<Env>(Arc::new(Env {
            clock: Arc::new(self.clock.clone()),
            uuids,
        }));
        app.provides::<ServerOptions>(Arc::new(ServerOptions {
            host: None,
            port: 3773,
            base_dir: "/nowhere".into(),
            state_dir: self.state_dir.clone(),
            cwd: "/nowhere".into(),
            static_dir: None,
            no_browser: true,
            auto_bootstrap_project_from_cwd: false,
        }));
        let threads = THREADS.map(|(name, subagent)| {
            (
                id::<ThreadId>(name),
                ThreadRecords::of(thread(name, subagent)),
            )
        });
        let reads = FakeReads {
            threads: threads.into(),
        };
        if !self.stored {
            app.provides::<dyn Reads>(Arc::new(reads));
        }
        app.provides::<dyn AdapterCatalog>(Arc::new(Catalog(
            Arc::clone(&self.adapters),
            Arc::clone(&self.off),
        )));
        if !self.own_settings {
            app.provides::<dyn SettingsReader>(self.settings.clone());
            app.provides::<dyn SettingsWriter>(self.settings.clone());
        }
        *self.needs.lock().unwrap() = Some(Needs {
            credentials: app.needs::<dyn McpCredentials>(),
            sessions: app.needs::<McpSessions>(),
        });
        if self.bare {
            return;
        }
        app.provides::<dyn LinkSessions>(self.links.clone());
        app.provides::<dyn AgentFeedback>(Arc::new(Feedback(self.offered)));
        add_tool(app, "send_to_user", send_to_user);
        add_tool(app, "t3_background_wait", background_wait);
        for definition in DEFINITIONS.iter() {
            let name = definition.name.as_str();
            // Those of the endpoint itself, and those behind a flag.
            if !name.starts_with("t3_widget_")
                && ![
                    "send_to_user",
                    "t3_background_wait",
                    "tool_search",
                    "tool_call",
                ]
                .contains(&name)
            {
                add_tool(app, name, |_: ToolCall| async {
                    Err(ToolError::Internal("not faked".to_owned()))
                });
            }
        }
    }
}

pub struct World {
    /// Add an instance here to give it an adapter.
    pub adapters: Arc<Mutex<Vec<String>>>,
    /// Add one of them here to switch it off.
    pub off: Arc<Mutex<Vec<String>>>,
    pub clock: ManualClock,
    pub settings: Arc<Settings>,
    /// Who may call from outside a thread, unless the services bring their own.
    pub links: Arc<Links>,
    pub credentials: Arc<dyn McpCredentials>,
    pub sessions: Arc<McpSessions>,
    app: App,
    handler: MethodRouter,
    gateway: MethodRouter,
}

pub struct Answer {
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub body: Body,
}

impl World {
    pub fn new() -> Self {
        Self::of(false, false, Path::new("/nowhere"), false, false, &[])
    }

    /// [`Self::new`] as talia is: agents are offered no feedback.
    pub fn without_feedback() -> Self {
        Self::of_offering(
            false,
            false,
            false,
            Path::new("/nowhere"),
            false,
            false,
            &[],
        )
    }

    /// The fakes, and `services` besides.
    pub fn beside(services: &dyn Feature) -> Self {
        Self::of(
            false,
            false,
            Path::new("/nowhere"),
            false,
            false,
            &[services],
        )
    }

    /// The server's own tools over these services, without fakes.
    pub fn with_tools(state_dir: &Path, services: &dyn Feature) -> Self {
        Self::of(
            true,
            false,
            state_dir,
            false,
            false,
            &[services, &AgentToolsFeature],
        )
    }

    /// [`Self::with_tools`] with `more` beside the services.
    pub fn with_more(state_dir: &Path, services: &dyn Feature, more: &dyn Feature) -> Self {
        let tools = &[services, more, &AgentToolsFeature];
        Self::of(true, false, state_dir, false, false, tools)
    }

    /// [`Self::with_tools`] with `services` bringing the settings too.
    pub fn with_settings(state_dir: &Path, services: &[&dyn Feature]) -> Self {
        let tools = &[services, &[&AgentToolsFeature as &dyn Feature]].concat();
        Self::of(true, false, state_dir, true, false, tools)
    }

    /// [`Self::stored`] with ids shaped as the server's.
    pub fn stored_with_real_ids(state_dir: &Path, services: &dyn Feature) -> Self {
        let tools = &[services, &AgentToolsFeature];
        Self::of(true, true, state_dir, false, true, tools)
    }

    /// The same, with `services` bringing the threads from a real store.
    pub fn stored(state_dir: &Path, services: &dyn Feature) -> Self {
        Self::of(
            true,
            true,
            state_dir,
            false,
            false,
            &[services, &AgentToolsFeature],
        )
    }

    /// What the web app would get back.
    pub async fn rpc(&self, method: &str, payload: Value) -> Result<Value, RpcError> {
        let request = RpcRequest::local(method, payload);
        self.app.rpc.call(request).await
    }

    fn of(
        bare: bool,
        stored: bool,
        state_dir: &Path,
        own_settings: bool,
        real_ids: bool,
        more: &[&dyn Feature],
    ) -> Self {
        let offered = true;
        Self::of_offering(
            offered,
            bare,
            stored,
            state_dir,
            own_settings,
            real_ids,
            more,
        )
    }

    fn of_offering(
        offered: bool,
        bare: bool,
        stored: bool,
        state_dir: &Path,
        own_settings: bool,
        real_ids: bool,
        more: &[&dyn Feature],
    ) -> Self {
        let around = Surroundings {
            offered,
            clock: ManualClock::at(0),
            settings: Arc::new(Settings(Mutex::new(json!({})), Mutex::default())),
            needs: Mutex::default(),
            bare,
            stored,
            own_settings,
            real_ids,
            state_dir: state_dir.to_owned(),
            adapters: Arc::default(),
            off: Arc::default(),
            links: Arc::default(),
        };
        let feature = McpFeature {
            random: Arc::new(SeededRandom::from_number(1)),
            variables: |name| match name {
                "SET" => Some("value".to_owned()),
                // The webhooks' receiver is on this machine.
                "T3CODE_MCP_WEBHOOK_ALLOWED_HOSTS" => Some("127.0.0.1".to_owned()),
                _ => None,
            },
            login_shell: || None,
        };
        let app = talia_app::assemble(&[&[&around as &dyn Feature, &feature], more].concat())
            .expect("they fit");
        let handler = |path: &str| {
            let route = app.http.iter().find(|route| route.path == path);
            route.expect("it is registered").handler.clone()
        };
        let (handler, gateway) = (handler("/mcp"), handler("/mcp/up/{*name}"));
        let needs = around.needs.lock().unwrap().take().unwrap();
        Self {
            adapters: Arc::clone(&around.adapters),
            off: Arc::clone(&around.off),
            links: Arc::clone(&around.links),
            clock: around.clock,
            settings: around.settings,
            credentials: Arc::clone(needs.credentials.get()),
            sessions: Arc::clone(needs.sessions.get()),
            app,
            handler,
            gateway,
        }
    }

    pub fn set(&self, settings: Value) {
        *self.settings.0.lock().unwrap() = settings;
    }

    /// The next change of the fake settings waits at the gate.
    pub fn hold_next_change(&self) -> Arc<Gate> {
        let gate = Arc::new(Gate::default());
        *self.settings.1.lock().unwrap() = Some(Arc::clone(&gate));
        gate
    }

    /// What the server runs once it is up.
    pub async fn start_background(&self) {
        self.start(Phase::Background).await;
    }

    pub async fn start(&self, only: Phase) {
        for (phase, _, hook) in &self.app.start {
            if *phase == only {
                hook(CancellationToken::new()).await.expect("it starts");
            }
        }
    }

    pub async fn stop(&self) {
        for (_, hook) in &self.app.stop {
            hook().await.expect("it stops");
        }
    }

    /// Signs a thread's agent in.
    pub async fn sign_in(&self, thread: &str) -> (Arc<McpSession>, McpLease) {
        let instance = if thread == "thread-codex" || thread.starts_with("t-") {
            CODEX
        } else {
            CLAUDE
        };
        let thread = id::<ThreadId>(thread);
        let lease = self.credentials.prepare(&thread, &id(instance)).await;
        (self.sessions.read(&thread).expect("a session"), lease)
    }

    pub async fn send(&self, request: Request<Body>) -> Answer {
        let response = self.handler.clone().call(request, ()).await;
        let (parts, body) = response.into_parts();
        Answer {
            status: parts.status,
            headers: parts.headers,
            body,
        }
    }

    /// As [`send`](Self::send), going on by itself while the test does other
    /// things.
    pub fn sending(&self, request: Request<Body>) -> tokio::task::JoinHandle<Answer> {
        let handler = self.handler.clone();
        tokio::spawn(async move {
            let response = handler.call(request, ()).await;
            let (parts, body) = response.into_parts();
            Answer {
                status: parts.status,
                headers: parts.headers,
                body,
            }
        })
    }

    /// A request to the gateway for the user's own servers.
    pub async fn relay(&self, request: Request<Body>) -> Answer {
        let response = self.gateway.clone().call(request, ()).await;
        let (parts, body) = response.into_parts();
        Answer {
            status: parts.status,
            headers: parts.headers,
            body,
        }
    }

    /// One request in an MCP session of its own.
    pub async fn ask(&self, session: &McpSession, method: &str, params: Value) -> Value {
        let authorization = session.authorization.reveal();
        self.ask_as(authorization, method, params).await
    }

    pub async fn ask_as(&self, authorization: &str, method: &str, params: Value) -> Value {
        self.ask_with(authorization, json!({}), method, params)
            .await
    }

    /// [`Self::ask_as`] of a client that declared `capabilities`.
    pub async fn ask_with(
        &self,
        authorization: &str,
        capabilities: Value,
        method: &str,
        params: Value,
    ) -> Value {
        let post = |body: Value| {
            Request::post("/mcp")
                .header("authorization", authorization)
                .header("content-type", "application/json")
                .header("accept", "application/json, text/event-stream")
                .body(Body::from(body.to_string()))
                .unwrap()
        };
        let begin = self.send(post(json!({
            "jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {
                "protocolVersion": "2025-06-18", "capabilities": capabilities,
                "clientInfo": { "name": "talia", "version": "1" },
            },
        })));
        let id = begin.await.headers["mcp-session-id"].clone();
        let mut request = post(json!({
            "jsonrpc": "2.0", "id": 1, "method": method, "params": params,
        }));
        request.headers_mut().insert("mcp-session-id", id);
        let text = self.send(request).await.text().await;
        serde_json::from_str(&text).unwrap_or(Value::String(text))
    }

    /// Whether the endpoint takes a credential.
    pub async fn takes(&self, session: &McpSession) -> bool {
        let request = Request::post("/mcp")
            .header("authorization", session.authorization.reveal())
            .body(Body::empty())
            .unwrap();
        self.send(request).await.status != StatusCode::UNAUTHORIZED
    }
}

impl Answer {
    pub async fn text(self) -> String {
        let bytes = axum::body::to_bytes(self.body, usize::MAX).await.unwrap();
        String::from_utf8(bytes.to_vec()).unwrap()
    }
}

pub fn names(session: &McpSession) -> BTreeSet<String> {
    let names = session.capabilities.iter();
    names.map(|capability| format!("{capability:?}")).collect()
}
