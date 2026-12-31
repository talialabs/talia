//! An OpenCode 1.x server in the test's own process, as scripted as upstream's
//! fake SDK: its sessions are lists of messages the test can read and change,
//! and each request is noted. Also the driver opened on it.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::State;
use axum::http::{Method, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};
use talia_kernel::{DriverFactory as _, testing::CountingUuids};
use talia_model::*;
use talia_opencode::{Host, OpenCodeFactory};
use talia_prims::ManualClock;
use talia_provider::{
    AdapterEvent, ContinuationRequest, Continuations, EnsureThread, McpSessions, OpenSession,
    ReportedEvents, RuntimePolicy, SessionRuntime, StartTurn, TurnMessage,
};
use tokio::sync::{broadcast, mpsc, oneshot};

pub const MODEL: &str = "anthropic/claude-parity";

/// What a test makes the server do, after or instead of its usual answer.
type Hook = Box<dyn FnMut(&mut World, &str) -> Result<(), ()> + Send>;

#[derive(Default)]
pub struct World {
    pub infos: HashMap<String, Value>,
    pub messages: HashMap<String, Vec<Value>>,
    pub children: HashSet<String>,
    /// `METHOD path`, and the body.
    pub calls: Vec<(String, Value)>,
    pub config: Value,
    /// `None`: the catalog has no limits for the model.
    pub limit: Option<Value>,
    /// Sessions that were made by a fork.
    pub forks: Vec<String>,
    /// By `fork`, `summarize`, `abort`, `delete` and `prompted`: what happens
    /// after the usual answer. An `Err` makes the request fail.
    pub hooks: HashMap<&'static str, Hook>,
    /// The next answer is given only when this is let go.
    pub answer_after: Option<oneshot::Receiver<()>>,
}

impl World {
    pub fn requests(&self, call: &str) -> Vec<Value> {
        let found = self.calls.iter().filter(|(name, _)| name == call);
        found.map(|(_, body)| body.clone()).collect()
    }

    fn hook(&mut self, name: &'static str, session: &str) -> Result<(), ()> {
        let Some(mut hook) = self.hooks.remove(name) else {
            return Ok(());
        };
        let result = hook(self, session);
        self.hooks.entry(name).or_insert(hook);
        result
    }

    fn create(&mut self, id: &str, permission: Value) -> Value {
        let info = json!({
            "id": id, "directory": "/work", "title": "New session",
            "permission": permission, "time": {"created": 1, "updated": 1},
        });
        self.infos.insert(id.to_owned(), info.clone());
        self.messages.entry(id.to_owned()).or_default();
        info
    }
}

pub fn user(id: &str, text: &str) -> Value {
    json!({
        "info": {
            "id": id, "role": "user", "time": {"created": 1}, "agent": "build",
            "model": {"providerID": "anthropic", "modelID": "claude-parity"},
        },
        "parts": [{"type": "text", "text": text}],
    })
}

pub fn reply(id: &str, parts: Value) -> Value {
    json!({
        "info": {"id": id, "role": "assistant", "time": {"created": 1, "completed": 2}},
        "parts": parts,
    })
}

pub fn said(id: &str, text: &str) -> Value {
    reply(id, json!([{"type": "text", "text": text}]))
}

/// A request to compact, which keeps the turns from `kept_from` on.
pub fn compaction_request(id: &str, kept_from: Option<&str>) -> Value {
    let mut part = json!({"type": "compaction", "auto": false});
    if let Some(from) = kept_from {
        part["tail_start_id"] = json!(from);
    }
    json!({
        "info": {"id": id, "role": "user", "time": {"created": 3}, "agent": "build"},
        "parts": [part],
    })
}

pub fn summary(id: &str, text: &str) -> Value {
    json!({
        "info": {
            "id": id, "role": "assistant", "time": {"created": 1, "completed": 2},
            "summary": true, "finish": "stop",
            "tokens": {"input": 100, "output": 20, "reasoning": 0, "cache": {"read": 0, "write": 0}},
        },
        "parts": [{"type": "text", "text": text}],
    })
}

#[derive(Clone)]
pub struct Fake {
    pub world: Arc<Mutex<World>>,
    events: broadcast::Sender<Value>,
    pub url: String,
}

impl Fake {
    pub async fn start() -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let world = World {
            config: json!({}),
            limit: Some(json!({"context": 200_000, "output": 32_000})),
            ..World::default()
        };
        let fake = Self {
            world: Arc::new(Mutex::new(world)),
            events: broadcast::channel(64).0,
            url: format!("http://{}", listener.local_addr().unwrap()),
        };
        let app = Router::new().fallback(answer).with_state(fake.clone());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        fake
    }

    pub fn world(&self) -> MutexGuard<'_, World> {
        self.world.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn push(&self, event: Value) {
        self.events.send(event).unwrap();
    }

    pub fn on(
        &self,
        name: &'static str,
        hook: impl FnMut(&mut World, &str) -> Result<(), ()> + Send + 'static,
    ) {
        self.world().hooks.insert(name, Box::new(hook));
    }

    fn respond(&self, method: &Method, path: &str, body: Value) -> Result<Value, StatusCode> {
        let mut world = self.world();
        if *method != Method::GET {
            world.calls.push((format!("{method} {path}"), body.clone()));
        }
        let words: Vec<&str> = path.trim_start_matches('/').split('/').collect();
        let failed = StatusCode::INTERNAL_SERVER_ERROR;
        let answer = match (method.as_str(), words.as_slice()) {
            ("GET", ["global", "health"]) => json!({"healthy": true, "version": "1.15.13"}),
            ("GET", ["config"]) => world.config.clone(),
            ("GET", ["provider"]) => {
                let model = match &world.limit {
                    Some(limit) => json!({"limit": limit}),
                    None => json!({}),
                };
                json!({"all": [{"id": "anthropic", "models": {"claude-parity": model}}]})
            }
            ("GET", ["session", "status"]) => json!({}),
            ("POST", ["session"]) => {
                let id = format!("ses-{}", world.infos.len() + 1);
                world.create(&id, body["permission"].clone())
            }
            ("GET", ["session", id]) => {
                world.infos.get(*id).cloned().ok_or(StatusCode::NOT_FOUND)?
            }
            ("PATCH", ["session", _]) => json!(true),
            ("DELETE", ["session", id]) => {
                world.hook("delete", id).map_err(|()| failed)?;
                world.infos.remove(*id);
                json!(world.messages.remove(*id).is_some())
            }
            ("GET", ["session", id, "message"]) => {
                json!(world.messages.get(*id).ok_or(StatusCode::NOT_FOUND)?)
            }
            ("POST", ["session", id, "message"]) => {
                let message = json!({
                    "info": {"id": body["messageID"], "role": "user", "time": {"created": 4}},
                    "parts": body["parts"],
                });
                world.messages.get_mut(*id).ok_or(failed)?.push(message);
                world.hook("prompted", id).map_err(|()| failed)?;
                json!({})
            }
            ("GET", ["session", id, "children"]) => {
                if world.children.contains(*id) {
                    json!([{"id": "child"}])
                } else {
                    json!([])
                }
            }
            ("POST", ["session", id, "fork"]) => {
                let source = world.messages.get(*id).ok_or(failed)?;
                let end = source
                    .iter()
                    .position(|message| message["info"]["id"] == body["messageID"]);
                let kept = source[..end.unwrap_or(source.len())].to_vec();
                let copy = format!("copy-{}", world.forks.len() + 1);
                world.forks.push(copy.clone());
                let messages = kept
                    .into_iter()
                    .enumerate()
                    .map(|(at, mut message)| {
                        message["info"]["id"] = json!(format!("{copy}-{at}"));
                        message
                    })
                    .collect();
                let info = world.create(&copy, json!([]));
                world.messages.insert(copy.clone(), messages);
                world.hook("fork", &copy).map_err(|()| failed)?;
                info
            }
            ("POST", ["session", id, "summarize"]) => {
                // The request, and a finished summary.
                let request = compaction_request(&format!("{id}-compaction"), None);
                let mut done = summary(&format!("{id}-summary"), "summary");
                done["info"]["parentID"] = request["info"]["id"].clone();
                let messages = world.messages.get_mut(*id).ok_or(failed)?;
                messages.extend([request, done]);
                world.hook("summarize", id).map_err(|()| failed)?;
                json!(true)
            }
            ("POST", ["session", id, "abort"]) => {
                world.hook("abort", id).map_err(|()| failed)?;
                json!(true)
            }
            ("POST", ["session", _, "prompt_async"]) => json!(true),
            _ => return Err(StatusCode::NOT_FOUND),
        };
        Ok(answer)
    }
}

async fn answer(State(fake): State<Fake>, method: Method, uri: Uri, body: Bytes) -> Response {
    let path = uri.path();
    if path == "/event" {
        let events = fake.events.subscribe();
        let stream = futures_util::stream::unfold(events, |mut events| async move {
            let event = events.recv().await.ok()?;
            let frame = format!("data: {event}\n\n");
            Some((Ok::<_, std::convert::Infallible>(frame), events))
        });
        let kind = [(header::CONTENT_TYPE, "text/event-stream")];
        return (kind, Body::from_stream(stream)).into_response();
    }
    let body = serde_json::from_slice(&body).unwrap_or(Value::Null);
    match fake.respond(&method, path, body) {
        Ok(answer) => {
            let held = fake.world().answer_after.take();
            if let Some(held) = held {
                let _ = held.await;
            }
            let kind = [(header::CONTENT_TYPE, "application/json")];
            (kind, answer.to_string()).into_response()
        }
        Err(status) => (status, "{}").into_response(),
    }
}

fn from<T: serde::de::DeserializeOwned>(value: Value) -> T {
    talia_contracts::stored::as_written(|| serde_json::from_value(value)).unwrap()
}

pub fn selection() -> ModelSelection {
    from(json!({"instanceId": "opencode", "model": MODEL}))
}

pub fn policy() -> RuntimePolicy {
    RuntimePolicy {
        runtime_mode: from(json!("full-access")),
        interaction_mode: from(json!("default")),
        cwd: Some("/work".to_owned()),
        approval_policy: None,
        sandbox_policy: None,
        max_runtime_mode: None,
        workspace: None,
        environment: Default::default(),
    }
}

/// Where a session of the driver runs.
pub struct Place<'a> {
    /// The configured server, or the program that starts one.
    pub config: Value,
    pub home: &'a std::path::Path,
    pub clock: &'a ManualClock,
}

/// A session of the driver there.
pub async fn open_session(
    place: &Place<'_>,
    switch: &Arc<AtomicBool>,
    continuations: Arc<Continuations>,
    mcp: Arc<McpSessions>,
) -> (Arc<dyn SessionRuntime>, ReportedEvents) {
    let compacts = switch.load(Ordering::Relaxed);
    let home = place.home;
    let read = Arc::clone(switch);
    let factory = OpenCodeFactory::new(Host {
        env: talia_kernel::Env {
            clock: Arc::new(place.clock.clone()),
            uuids: Arc::new(CountingUuids::default()),
        },
        process_env: Default::default(),
        home: home.to_owned(),
        cwd: home.to_owned(),
        state_dir: home.to_owned(),
        attachments_dir: home.to_owned(),
        mcp,
        continuations,
        background_compaction: Arc::new(move || read.load(Ordering::Relaxed)),
        scopes: Default::default(),
        snapshots: talia_app::Want::absent(),
    });
    let config = json!({"driver": "opencode", "config": place.config});
    let adapter = factory.adapter(&from(json!("opencode")), &config).unwrap();
    let opened = adapter
        .open_session(OpenSession {
            thread_id: from(json!("thread")),
            provider_session_id: from(json!("session")),
            model_selection: selection(),
            runtime_policy: policy(),
            allow_prompt_suggestions: false,
            background_compaction: compacts,
            resume_from: None,
            initial_native_thread_id: None,
            item_identity_v2: true,
        })
        .await
        .unwrap();
    (opened.runtime, opened.events)
}

/// The same with one thread.
pub async fn open(
    place: &Place<'_>,
    switch: &Arc<AtomicBool>,
    continuations: Arc<Continuations>,
    mcp: Arc<McpSessions>,
) -> (Arc<dyn SessionRuntime>, ReportedEvents, ProviderThread) {
    let (runtime, events) = open_session(place, switch, continuations, mcp).await;
    let thread = runtime
        .ensure_thread(EnsureThread {
            thread_id: from(json!("thread")),
            title: None,
            model_selection: selection(),
            runtime_policy: policy(),
            provider_session_id: None,
            existing: None,
            force_new: false,
        })
        .await
        .unwrap();
    (runtime, events, thread)
}

/// The `run`th turn of the thread.
pub fn start_turn(thread: &ProviderThread, run: i64, text: &str) -> StartTurn {
    let app_thread = from(json!({
        "id": "thread", "createdBy": "user", "creationSource": "web",
        "projectId": "project", "title": "A test",
        "providerInstanceId": "opencode", "modelSelection": selection(),
        "runtimeMode": "full-access", "interactionMode": "default",
        "branch": null, "worktreePath": null,
        "activeProviderThreadId": thread.id,
        "lineage": {
            "parentThreadId": null, "relationshipToParent": null,
            "rootThreadId": "thread",
        },
        "forkedFrom": null, "createdAt": thread.created_at,
        "updatedAt": thread.created_at, "archivedAt": null,
        "settledOverride": null, "settledAt": null, "lastVisitedAt": null,
        "deletedAt": null,
    }));
    StartTurn {
        app_thread,
        thread_id: from(json!("thread")),
        run_id: from(json!(format!("run-{run}"))),
        run_ordinal: run,
        native_thread_has_turns: None,
        provider_turn_ordinal: run,
        restart_continuation_of: None,
        resume: false,
        attempt_id: from(json!(format!("attempt-{run}"))),
        root_node_id: from(json!(format!("node-{run}"))),
        provider_thread: thread.clone(),
        message: TurnMessage {
            message_id: from(json!(format!("message-{run}"))),
            text: text.to_owned(),
            attachments: Vec::new(),
            created_by: "user".to_owned(),
            creation_source: "web".to_owned(),
            scheduled_task_id: None,
            sender_thread_id: None,
            carried_steers: Vec::new(),
        },
        inline_context_length: None,
        model_selection: selection(),
        runtime_policy: policy(),
        app_context: Vec::new(),
        agent_feedback: None,
    }
}

/// A session of the driver on a fake server, with one thread.
pub struct Opened {
    pub fake: Fake,
    pub runtime: Arc<dyn SessionRuntime>,
    pub events: ReportedEvents,
    /// The runs the session asks for.
    pub offers: Option<mpsc::UnboundedReceiver<ContinuationRequest>>,
    pub thread: ProviderThread,
    /// `backgroundCompactionEnabled`.
    pub switch: Arc<AtomicBool>,
    runs: i64,
    _home: tempfile::TempDir,
}

impl Opened {
    pub async fn new(compacts: bool) -> Self {
        let fake = Fake::start().await;
        let home = tempfile::tempdir().unwrap();
        let switch = Arc::new(AtomicBool::new(compacts));
        let continuations = Arc::new(Continuations::default());
        let offers = continuations.requests();
        let place = Place {
            config: json!({ "serverUrl": fake.url }),
            home: home.path(),
            clock: &ManualClock::at(0),
        };
        let (runtime, events, thread) =
            open(&place, &switch, continuations, Default::default()).await;
        Self {
            fake,
            runtime,
            events,
            offers,
            thread,
            switch,
            runs: 0,
            _home: home,
        }
    }

    pub fn selection() -> ModelSelection {
        selection()
    }

    /// The thread's session of OpenCode.
    pub fn native(&self) -> String {
        native(&self.thread)
    }

    pub async fn start(&mut self, text: &str) -> StartTurn {
        let turn = self.turn(text);
        self.runtime.start_turn(turn.clone()).await.unwrap();
        turn
    }

    pub fn turn(&mut self, text: &str) -> StartTurn {
        self.runs += 1;
        start_turn(&self.thread, self.runs, text)
    }

    /// The sessions of OpenCode that prompts were sent to.
    pub fn prompted(&self) -> Vec<String> {
        let world = self.fake.world();
        world
            .calls
            .iter()
            .filter_map(|(call, _)| call.strip_prefix("POST /session/"))
            .filter_map(|call| call.strip_suffix("/prompt_async"))
            .map(str::to_owned)
            .collect()
    }

    /// The next event `wanted` accepts.
    pub async fn event<T>(&mut self, mut wanted: impl FnMut(AdapterEvent) -> Option<T>) -> T {
        loop {
            let next = tokio::time::timeout(Duration::from_secs(20), self.events.recv());
            let event = next.await.expect("no such event came").unwrap().unwrap();
            if let Some(found) = wanted(event) {
                return found;
            }
        }
    }
}

pub fn native(thread: &ProviderThread) -> String {
    let native = thread.native_thread_ref.as_ref().unwrap();
    native.native_id.as_ref().unwrap().as_str().to_owned()
}
