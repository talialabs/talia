//! An OpenCode 2 server in the test's own process, and the turns that a
//! deleted or a stopped session leaves behind.

use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::extract::State;
use axum::http::{Method, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};
use talia_model::*;
use talia_provider::{
    AdapterEvent, AdapterEvents, Continuations, Disposition, SessionRuntime, TerminalStatus,
};
use tokio::sync::broadcast;

use super::fake::{open, start_turn};

const SESSION: &str = "ses_1";

#[derive(Clone)]
struct Server {
    events: broadcast::Sender<Value>,
    /// `METHOD path` of what changes something.
    calls: Arc<Mutex<Vec<String>>>,
    /// The session was deleted by somebody else.
    deleted: Arc<AtomicBool>,
}

async fn answer(State(server): State<Server>, method: Method, uri: Uri) -> Response {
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
        calls.push(format!("{method} {path}"));
    }
    let json = |status: StatusCode, value: Value| {
        let kind = [(header::CONTENT_TYPE, "application/json")];
        (status, kind, value.to_string()).into_response()
    };
    let deleted = server.deleted.load(std::sync::atomic::Ordering::Relaxed);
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
        ("GET", _) => json(StatusCode::OK, json!({"data": []})),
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
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let server = Server {
            events: broadcast::channel(64).0,
            calls: Arc::default(),
            deleted: Arc::default(),
        };
        let app = Router::new().fallback(answer).with_state(server.clone());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let home = tempfile::tempdir().unwrap();
        let continuations = Arc::new(Continuations::default());
        let switch = Arc::new(AtomicBool::new(false));
        let (runtime, events, thread) = open(&url, home.path(), &switch, continuations).await;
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
        self.runtime.start_turn(turn).await.unwrap();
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
        let calls = self.server.calls.lock();
        let calls = calls.unwrap_or_else(PoisonError::into_inner);
        calls.iter().filter(|call| call.ends_with(ending)).count()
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
    second
        .server
        .deleted
        .store(true, std::sync::atomic::Ordering::Relaxed);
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
