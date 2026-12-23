//! An OpenCode 2 server in the test's own process, and what happens around a
//! turn that its events do not carry: a command that runs nothing, a deleted or
//! a stopped session, a request that hangs.

use std::sync::atomic::{AtomicBool, AtomicU16, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::State;
use axum::http::{Method, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};
use talia_model::*;
use talia_provider::{
    AdapterEvent, AdapterEvents, Continuations, Disposition, McpSession, McpSessions, McpTools,
    Secret, SessionRuntime, TerminalStatus,
};
use tokio::sync::broadcast;

use super::fake::{open, start_turn};

const SESSION: &str = "ses_1";

#[derive(Clone)]
struct Server {
    events: broadcast::Sender<Value>,
    /// `METHOD path` of what changes something, and the body.
    calls: Arc<Mutex<Vec<(String, Value)>>>,
    /// The session was deleted by somebody else.
    deleted: Arc<AtomicBool>,
    /// The next prompt is never answered.
    hangs: Arc<AtomicBool>,
    /// The status a command is answered with, when not 0.
    command_fails: Arc<AtomicU16>,
}

async fn answer(State(server): State<Server>, method: Method, uri: Uri, body: Bytes) -> Response {
    let path = uri.path();
    if path == "/api/event" {
        let events = server.events.subscribe();
        let stream = futures_util::stream::unfold(events, |mut events| async move {
            let event = events.recv().await.ok()?;
            let frame = format!("data: {event}\n\n");
            Some((Ok::<_, std::convert::Infallible>(frame), events))
        });
        let kind = [(header::CONTENT_TYPE, "text/event-stream")];
        return (kind, Body::from_stream(stream)).into_response();
    }
    if method != Method::GET {
        let mut calls = server.calls.lock().unwrap_or_else(PoisonError::into_inner);
        let body = serde_json::from_slice(&body).unwrap_or_default();
        calls.push((format!("{method} {path}"), body));
    }
    let json = |status: StatusCode, value: Value| {
        let kind = [(header::CONTENT_TYPE, "application/json")];
        (status, kind, value.to_string()).into_response()
    };
    let deleted = server.deleted.load(Ordering::Relaxed);
    if path.ends_with("/prompt") && server.hangs.swap(false, Ordering::Relaxed) {
        std::future::pending::<()>().await;
    }
    if deleted && path.ends_with("/prompt") {
        let gone = json!({"_tag": "SessionNotFoundError", "message": "gone"});
        return json(StatusCode::NOT_FOUND, gone);
    }
    match (method.as_str(), path) {
        ("GET", "/api/info") => json(StatusCode::OK, json!({"version": "2.3.4", "pid": 1})),
        ("POST", "/api/session") => {
            let session = json!({"id": SESSION, "location": {"directory": "/work"}});
            json(StatusCode::OK, json!({"data": session}))
        }
        ("GET", "/api/session/active") => json(StatusCode::OK, json!({"data": {}})),
        ("GET", "/api/command") => json(StatusCode::OK, json!({"data": [{"name": "parity"}]})),
        ("GET", _) => json(StatusCode::OK, json!({"data": [], "cursor": {}})),
        ("POST", path) if path.ends_with("/command") => {
            match server.command_fails.load(Ordering::Relaxed) {
                0 => StatusCode::NO_CONTENT.into_response(),
                status => {
                    let status = StatusCode::from_u16(status).unwrap();
                    json(status, json!({"_tag": "InvalidRequestError"}))
                }
            }
        }
        ("POST", path) if path.ends_with("/interrupt") => {
            json(StatusCode::OK, json!({"interrupted": true}))
        }
        _ => StatusCode::NO_CONTENT.into_response(),
    }
}

/// A session of the driver on the fake, with one thread.
pub struct Second {
    server: Server,
    runtime: Arc<dyn SessionRuntime>,
    events: AdapterEvents,
    thread: ProviderThread,
    runs: i64,
    _home: tempfile::TempDir,
}

impl Second {
    pub async fn open() -> Self {
        Self::with(Arc::default()).await
    }

    async fn with(mcp: Arc<McpSessions>) -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let server = Server {
            events: broadcast::channel(64).0,
            calls: Arc::default(),
            deleted: Arc::default(),
            hangs: Arc::default(),
            command_fails: Arc::default(),
        };
        let app = Router::new().fallback(answer).with_state(server.clone());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let home = tempfile::tempdir().unwrap();
        let continuations = Arc::new(Continuations::default());
        let switch = Arc::new(AtomicBool::new(false));
        let (runtime, events, thread) = open(&url, home.path(), &switch, continuations, mcp).await;
        Self {
            server,
            runtime,
            events,
            thread,
            runs: 0,
            _home: home,
        }
    }

    pub async fn start(&mut self, text: &str) {
        self.runs += 1;
        let turn = start_turn(&self.thread, self.runs, text);
        let started = self.runtime.start_turn(turn);
        let started = tokio::time::timeout(Duration::from_secs(20), started);
        started.await.expect("the turn never started").unwrap();
    }

    fn calls(&self) -> std::sync::MutexGuard<'_, Vec<(String, Value)>> {
        let calls = self.server.calls.lock();
        calls.unwrap_or_else(PoisonError::into_inner)
    }

    fn push(&self, kind: &str, data: Value) {
        let event = json!({"id": "evt", "created": 1, "type": kind, "data": data});
        self.server.events.send(event).unwrap();
    }

    /// An event of the session's execution.
    pub fn execution(&self, kind: &str) {
        self.push(kind, json!({"sessionID": SESSION}));
    }

    /// The agent says `words`, and the turn shows them.
    pub async fn said(&mut self, words: &str) {
        let data = json!({
            "sessionID": SESSION, "assistantMessageID": format!("msg_{words}"),
            "ordinal": 0, "text": words,
        });
        self.push("session.text.ended", data);
        self.event(|event| match event {
            AdapterEvent::MessageUpdated(message) => (message.text == words).then_some(()),
            _ => None,
        })
        .await;
    }

    /// How the next turn to end did.
    pub async fn ended(&mut self) -> TerminalStatus {
        self.event(|event| match event {
            AdapterEvent::TurnTerminal { status, .. } => Some(status),
            _ => None,
        })
        .await
    }

    pub fn requests(&self, ending: &str) -> usize {
        let calls = self.calls();
        let found = calls.iter().filter(|(call, _)| call.ends_with(ending));
        found.count()
    }

    async fn event<T>(&mut self, mut wanted: impl FnMut(AdapterEvent) -> Option<T>) -> T {
        loop {
            let next = tokio::time::timeout(Duration::from_secs(20), self.events.recv());
            let event = next.await.expect("no such event came").unwrap().unwrap();
            if let Some(found) = wanted(event) {
                return found;
            }
        }
    }
}

#[tokio::test]
async fn a_session_deleted_by_somebody_else_breaks_the_thread() {
    let mut second = Second::open().await;
    second.server.deleted.store(true, Ordering::Relaxed);
    second.start("one").await;
    let (status, disposition) = second
        .event(|event| match event {
            AdapterEvent::TurnTerminal {
                status,
                disposition,
                ..
            } => Some((status, disposition)),
            _ => None,
        })
        .await;
    assert_eq!(disposition, Disposition::Broken);
    let TerminalStatus::Failed(failure) = status else {
        panic!("{status:?}");
    };
    assert!(failure.failure.message.contains("no longer exists"));
}

#[tokio::test]
async fn a_command_that_runs_nothing_ends_its_turn() {
    let mut second = Second::open().await;
    second.start("/parity now").await;
    assert!(matches!(
        second.ended().await,
        TerminalStatus::Completed { .. }
    ));
    assert_eq!(second.requests("/command"), 1);

    second.server.command_fails.store(400, Ordering::Relaxed);
    let turn = start_turn(&second.thread, 2, "/parity again");
    second.runtime.start_turn(turn).await.unwrap_err();
    assert!(matches!(second.ended().await, TerminalStatus::Failed(_)));
}

#[tokio::test]
async fn what_a_given_up_execution_asks_is_refused_and_not_shown() {
    let mut second = Second::open().await;
    second.start("one").await;
    second.execution("session.execution.started");
    second.said("first").await;
    second.start("two").await;
    second.ended().await;

    let asked = json!({
        "sessionID": SESSION, "id": "per_1", "action": "shell",
        "resources": ["rm -r ."], "save": [],
    });
    second.push("permission.asked", asked);
    second.execution("session.execution.interrupted");
    second.execution("session.execution.started");
    second.execution("session.execution.succeeded");
    let shown = second
        .event(|event| match event {
            AdapterEvent::RuntimeRequestUpdated { .. } => Some(true),
            AdapterEvent::TurnTerminal { .. } => Some(false),
            _ => None,
        })
        .await;
    assert!(!shown);
    // The refusal is sent beside the events.
    let refused = async {
        while second.requests("/permission/per_1/reply") == 0 {
            tokio::task::yield_now().await;
        }
    };
    let refused = tokio::time::timeout(Duration::from_secs(20), refused);
    refused.await.expect("it was never refused");
}

#[tokio::test]
async fn a_skill_the_user_switched_off_is_denied() {
    let mcp = Arc::new(McpSessions::default());
    mcp.set(McpSession {
        thread_id: serde_json::from_value(json!("thread")).unwrap(),
        instance_id: serde_json::from_value(json!("opencode")).unwrap(),
        credential_id: "credential".to_owned(),
        endpoint: "http://127.0.0.1:9/mcp".to_owned(),
        authorization: Secret::new("Bearer token"),
        capabilities: Default::default(),
        subagent: false,
        tools: McpTools {
            disabled_skills: vec!["parity-review".to_owned()],
            ..McpTools::default()
        },
        project: None,
        missing_tools: Default::default(),
    });
    let second = Second::with(mcp).await;
    let calls = second.calls();
    let created = calls.iter().find(|(call, _)| call == "POST /api/session");
    let rules = created.unwrap().1["permissions"].as_array().unwrap();
    assert_eq!(
        rules.last().unwrap(),
        &json!({"action": "skill", "resource": "parity-review", "effect": "deny"})
    );
}

#[tokio::test]
async fn a_prompt_that_hangs_does_not_hold_up_the_next_turn() {
    let mut second = Second::open().await;
    second.server.hangs.store(true, Ordering::Relaxed);
    let turn = start_turn(&second.thread, 1, "one");
    let runtime = Arc::clone(&second.runtime);
    let hanging = tokio::spawn(async move { runtime.start_turn(turn).await });
    let sent = async {
        while second.requests("/prompt") == 0 {
            tokio::task::yield_now().await;
        }
    };
    let sent = tokio::time::timeout(Duration::from_secs(20), sent);
    sent.await.expect("no prompt was sent");

    second.runs = 1;
    second.start("two").await;
    assert!(matches!(
        second.ended().await,
        TerminalStatus::Interrupted { .. }
    ));
    second.execution("session.execution.interrupted");
    second.execution("session.execution.started");
    second.execution("session.execution.succeeded");
    assert!(matches!(
        second.ended().await,
        TerminalStatus::Completed { .. }
    ));
    hanging.abort();
}
