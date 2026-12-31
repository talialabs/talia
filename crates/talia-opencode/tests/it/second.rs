//! An OpenCode 2 server in the test's own process, and what happens around a
//! turn that its events do not carry: a command that runs nothing, a deleted or
//! a stopped session, a request that hangs.

use std::collections::HashMap;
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
use talia_prims::ManualClock;
use talia_provider::{
    AdapterEvent, ContinuationRequest, Continuations, Disposition, EnsureThread, InterruptTurn,
    McpSession, McpSessions, McpTools, ReportedEvents, RequestResponse, RollbackTarget,
    RollbackThread, Secret, SessionRuntime, SteerStatus, SteerTurn, TerminalStatus,
};
use tokio::sync::{Notify, broadcast, mpsc};

use super::fake::{Place, open, policy, selection, start_turn};

mod again;
mod attachments;
mod beside;
mod goals;
mod left;
mod lists;
mod reconnect;
mod user_tools;
mod wakes;

const SESSION: &str = "ses_1";

/// What the server keeps, whoever is connected to it.
#[derive(Default)]
struct World {
    /// The message a staged revert cuts from.
    revert: Option<String>,
    /// What was cut: by a commit that was asked for, or by a prompt.
    committed: bool,
    cut_by_prompt: bool,
    /// The next commit is made, and its answer lost.
    loses_commit: bool,
    /// The rules that were written last.
    rules: Value,
    /// What waits to be read.
    inbox: Vec<Value>,
    /// What it says runs beside the turns.
    jobs: Vec<Value>,
    /// What it knows of shells: the state and the whole output, by the id.
    shells: HashMap<String, Value>,
    /// The goal it answers when asked; without one the answer is of no use.
    goal: Option<Value>,
    /// How many reads of the scripts fail.
    deaf: usize,
    /// The models of the folder.
    models: Vec<Value>,
    /// The error the next removals of an MCP server are answered with.
    mcp_removal: Option<&'static str>,
    /// What it says runs.
    active: Vec<&'static str>,
    /// The status the next so many questions for that are answered with.
    active_fails: Option<(u16, usize)>,
    /// What the session's history has, the newest first.
    history: Vec<Value>,
    /// The session is not in its store.
    forgotten: bool,
    /// What waits for an answer.
    permissions: Vec<Value>,
    forms: Vec<Value>,
    /// The approvals it saved itself.
    saved: Value,
    /// Every read, with what it asks for.
    reads: Vec<String>,
}

impl World {
    /// A page of the history: what follows the cursor, which names a place.
    fn page(&self, asked: &str) -> Value {
        let value = |name: &str| {
            let named = asked.split('&').filter_map(|it| it.split_once('='));
            named.clone().find(|it| it.0 == name).map(|it| it.1)
        };
        // Either the order is asked for or the cursor has it.
        assert!(!(value("order").is_some() && value("cursor").is_some()));
        let from: usize = value("cursor").map_or(0, |it| it.parse().unwrap());
        let limit: usize = value("limit").map_or(50, |it| it.parse().unwrap());
        let all = self.history.iter();
        let all = all.filter(|it| value("type").is_none_or(|kind| it["type"] == *kind));
        let rest: Vec<&Value> = all.skip(from).collect();
        let next = (rest.len() > limit).then(|| (from + limit).to_string());
        let page = &rest[..limit.min(rest.len())];
        json!({"data": page, "cursor": { "next": next }})
    }
}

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
    /// The next request whose path ends so is answered only once released.
    stalls: Arc<Mutex<Option<&'static str>>>,
    stalled: Arc<AtomicBool>,
    release: Arc<Notify>,
    /// How many sessions were made.
    made: Arc<AtomicU16>,
    /// A staged revert can be neither committed nor cleared.
    reverts_fail: Arc<AtomicBool>,
    /// Nothing runs that a Stop could interrupt.
    idle: Arc<AtomicBool>,
    world: Arc<Mutex<World>>,
}

impl Server {
    fn world(&self) -> std::sync::MutexGuard<'_, World> {
        self.world.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A shell, or what it wrote since `cursor`.
    fn shell(&self, id: &str, cursor: usize) -> (StatusCode, Value) {
        let world = self.world();
        let (id, wants_output) = match id.strip_suffix("/output") {
            Some(id) => (id, true),
            None => (id, false),
        };
        let Some(shell) = world.shells.get(id) else {
            let gone = json!({"_tag": "ShellNotFoundError", "id": id, "message": "gone"});
            return (StatusCode::NOT_FOUND, gone);
        };
        let output = shell["output"].as_str().unwrap_or_default();
        let size = output.len();
        let output = &output[cursor.min(size)..];
        let read = json!({"output": output, "cursor": size, "size": size, "truncated": false});
        let info = json!({
            "id": id, "status": shell["status"], "exit": shell["exit"],
            "command": "watch", "time": {"started": 1000},
        });
        let data = if wants_output { read } else { info };
        (StatusCode::OK, json!({ "data": data }))
    }

    /// The answer about what the server keeps; `None` leaves it to the script.
    fn keep(&self, method: &Method, uri: &Uri, body: &Value) -> Option<(StatusCode, Value)> {
        let path = uri.path();
        if let Some(id) = path.strip_prefix("/api/shell/")
            && method == Method::GET
        {
            let mut asked = uri.query().unwrap_or_default().split('&');
            let cursor = asked.find_map(|it| it.strip_prefix("cursor="));
            return Some(self.shell(id, cursor.map_or(0, |it| it.parse().unwrap())));
        }
        if method == Method::DELETE && path.starts_with("/api/experimental/mcp/") {
            let tag = self.world().mcp_removal?;
            return Some((StatusCode::INTERNAL_SERVER_ERROR, json!({ "_tag": tag })));
        }
        let rest = path.strip_prefix("/api/session/")?;
        if rest == "active" {
            return None;
        }
        let (id, rest) = rest.split_once('/').unwrap_or((rest, ""));
        let mut world = self.world();
        let done = |data: Value| Some((StatusCode::OK, json!({ "data": data })));
        match (method.as_str(), rest) {
            ("GET", "") => {
                let mut info = json!({"id": id, "location": {"directory": "/work"}});
                if let Some(message) = &world.revert {
                    info["revert"] = json!({ "messageID": message });
                }
                if world.rules.is_array() {
                    info["permissions"] = world.rules.clone();
                }
                done(info)
            }
            ("PATCH", "") if body["permissions"].is_array() => {
                world.rules = body["permissions"].clone();
                None
            }
            ("GET", rest) if rest.starts_with("message/") && world.committed => {
                let gone = json!({"_tag": "MessageNotFoundError"});
                Some((StatusCode::NOT_FOUND, gone))
            }
            ("POST", "revert/stage") => {
                world.revert = body["messageID"].as_str().map(str::to_owned);
                None
            }
            ("POST", "revert/commit") => {
                world.committed |= world.revert.take().is_some();
                let lost = std::mem::take(&mut world.loses_commit);
                lost.then(|| (StatusCode::BAD_GATEWAY, json!({})))
            }
            ("DELETE", "revert") => {
                world.revert = None;
                None
            }
            ("GET", "inbox") => done(json!(world.inbox)),
            ("GET", "permission") => done(json!(world.permissions)),
            ("GET", "form") => done(json!(world.forms)),
            ("GET", "message") if world.forgotten => {
                let gone = json!({"_tag": "SessionNotFoundError", "message": "gone"});
                Some((StatusCode::NOT_FOUND, gone))
            }
            ("DELETE", rest) if rest.starts_with("inbox/") => {
                let gone = rest.trim_start_matches("inbox/").replace("%3A", ":");
                world.inbox.retain(|it| it["id"] != gone);
                None
            }
            ("POST", "prompt") if body["delivery"] == "steer" => {
                let item = json!({"id": body["id"], "type": "user", "delivery": "steer"});
                world.inbox.push(item);
                None
            }
            ("POST", "prompt") => {
                world.cut_by_prompt |= world.revert.take().is_some();
                None
            }
            ("POST", "fork") => {
                let number = self.made.fetch_add(1, Ordering::Relaxed) + 1;
                let revert = json!({ "messageID": world.revert });
                done(json!({
                    "id": format!("ses_{number}"), "location": {"directory": "/work"},
                    "revert": if world.revert.is_some() { revert } else { Value::Null },
                }))
            }
            _ => None,
        }
    }
}

async fn answer(State(server): State<Server>, method: Method, uri: Uri, body: Bytes) -> Response {
    let path = uri.path();
    if method == Method::GET {
        server.world().reads.push(uri.to_string());
    }
    let body: Value = serde_json::from_slice(&body).unwrap_or_default();
    if method != Method::GET {
        let mut calls = server.calls.lock().unwrap_or_else(PoisonError::into_inner);
        calls.push((format!("{method} {path}"), body.clone()));
    }
    let json = |status: StatusCode, value: Value| {
        let kind = [(header::CONTENT_TYPE, "application/json")];
        (status, kind, value.to_string()).into_response()
    };
    let stall = {
        let mut stalls = server.stalls.lock().unwrap_or_else(PoisonError::into_inner);
        stalls.take_if(|ending| path.ends_with(*ending)).is_some()
    };
    if stall {
        server.stalled.store(true, Ordering::Relaxed);
        server.release.notified().await;
    }
    if path == "/api/event" {
        let events = server.events.subscribe();
        let stream = futures_util::stream::unfold(events, |mut events| async move {
            let event = events.recv().await.ok()?;
            if event["type"] == "end-stream" {
                return None;
            }
            let frame = format!("data: {event}\n\n");
            Some((Ok::<_, std::convert::Infallible>(frame), events))
        });
        let kind = [(header::CONTENT_TYPE, "text/event-stream")];
        return (kind, Body::from_stream(stream)).into_response();
    }
    let deleted = server.deleted.load(Ordering::Relaxed);
    if path.ends_with("/prompt") && server.hangs.swap(false, Ordering::Relaxed) {
        std::future::pending::<()>().await;
    }
    if deleted && path.ends_with("/prompt") {
        let gone = json!({"_tag": "SessionNotFoundError", "message": "gone"});
        return json(StatusCode::NOT_FOUND, gone);
    }
    let revert = path.ends_with("/revert/commit") || path.ends_with("/revert");
    if revert && server.reverts_fail.load(Ordering::Relaxed) {
        return json(
            StatusCode::INTERNAL_SERVER_ERROR,
            json!({"_tag": "UnknownError"}),
        );
    }
    let kept = server.keep(&method, &uri, &body);
    if let Some((status, value)) = kept {
        return json(status, value);
    }
    match (method.as_str(), path) {
        ("GET", path) if path.contains("/message/") => {
            json(StatusCode::OK, json!({"data": {"type": "user"}}))
        }
        ("GET", "/api/info") => json(StatusCode::OK, json!({"version": "2.3.4", "pid": 1})),
        ("POST", "/api/session") => {
            let number = server.made.fetch_add(1, Ordering::Relaxed) + 1;
            let id = format!("ses_{number}");
            server.world().rules = body["permissions"].clone();
            let session = json!({"id": id, "location": {"directory": "/work"}});
            json(StatusCode::OK, json!({"data": session}))
        }
        ("POST", "/api/rpc/opencode.goal/get") => match &server.world().goal {
            Some(goal) => json(StatusCode::OK, json!({ "output": goal })),
            None => json(StatusCode::OK, json!({ "output": "nonsense" })),
        },
        ("GET", "/api/experimental/job") => {
            let asked = uri.query().unwrap_or_default();
            let mut world = server.world();
            if asked.contains("kind=codemode") && world.deaf > 0 {
                world.deaf -= 1;
                let busy = json!({"_tag": "ServiceUnavailableError"});
                return json(StatusCode::SERVICE_UNAVAILABLE, busy);
            }
            let mut jobs = world.jobs.clone();
            jobs.retain(|it| asked.contains(&format!("kind={}", it["kind"].as_str().unwrap())));
            json(StatusCode::OK, json!({ "data": jobs }))
        }
        ("GET", path) if path.starts_with("/api/fs/read/") => "not really".into_response(),
        ("GET", "/api/session/active") => {
            let mut world = server.world();
            if let Some((status, times)) = &mut world.active_fails
                && *times > 0
            {
                *times -= 1;
                let status = StatusCode::from_u16(*status).unwrap();
                return json(status, json!({"message": "Recovering"}));
            }
            let active: serde_json::Map<String, Value> = { world.active.iter() }
                .map(|id| ((*id).to_owned(), json!({"type": "running"})))
                .collect();
            json(StatusCode::OK, json!({ "data": active }))
        }
        ("GET", path) if path.ends_with("/message") => {
            let asked = uri.query().unwrap_or_default();
            json(StatusCode::OK, server.world().page(asked))
        }
        ("GET", "/api/model") => {
            let models = server.world().models.clone();
            json(StatusCode::OK, json!({ "data": models }))
        }
        ("GET", "/api/permission/saved") if !server.world().saved.is_null() => {
            let saved = server.world().saved.clone();
            json(StatusCode::OK, json!({ "data": saved }))
        }
        ("GET", "/api/skill") => json(StatusCode::OK, json!({"data": [{"id": "parity-review"}]})),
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
        ("POST", path) if path.ends_with("/reply") && path.contains("/form/") => {
            let over = json!({"_tag": "FormAlreadySettledError", "message": "over"});
            json(StatusCode::CONFLICT, over)
        }
        ("POST", path) if path.ends_with("/interrupt") => {
            let ran = !server.idle.load(Ordering::Relaxed);
            json(StatusCode::OK, json!({"interrupted": ran}))
        }
        _ => StatusCode::NO_CONTENT.into_response(),
    }
}

/// An `opencode` that does nothing but say that it listens at `url`, until it
/// is killed.
fn program(home: &std::path::Path, url: &str) -> std::path::PathBuf {
    let program = home.join("opencode");
    let script = format!(
        "#!/bin/sh
case \"$1\" in --version) echo 2.3.4; exit;; esac
echo \"opencode server listening on {url}\"
exec /usr/bin/tail -f /dev/null
"
    );
    std::fs::write(&program, script).unwrap();
    let runs = std::os::unix::fs::PermissionsExt::from_mode(0o755);
    std::fs::set_permissions(&program, runs).unwrap();
    program
}

/// A session of the driver on the fake, with one thread.
pub struct Second {
    server: Server,
    runtime: Arc<dyn SessionRuntime>,
    events: ReportedEvents,
    /// The runs it asked for.
    offers: mpsc::UnboundedReceiver<ContinuationRequest>,
    thread: ProviderThread,
    runs: i64,
    config: Value,
    clock: ManualClock,
    home: tempfile::TempDir,
}

impl Second {
    pub async fn open() -> Self {
        Self::with(Arc::default()).await
    }

    async fn with(mcp: Arc<McpSessions>) -> Self {
        Self::on(mcp, false).await
    }

    /// `owned`: talia starts the server, whose process here only says where
    /// the test's own listens.
    async fn on(mcp: Arc<McpSessions>, owned: bool) -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let server = Server {
            events: broadcast::channel(64).0,
            calls: Arc::default(),
            deleted: Arc::default(),
            hangs: Arc::default(),
            command_fails: Arc::default(),
            stalls: Arc::default(),
            stalled: Arc::default(),
            release: Arc::default(),
            made: Arc::default(),
            reverts_fail: Arc::default(),
            idle: Arc::default(),
            world: Arc::default(),
        };
        let app = Router::new().fallback(answer).with_state(server.clone());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let home = tempfile::tempdir().unwrap();
        let config = if owned {
            json!({ "binaryPath": program(home.path(), &url) })
        } else {
            json!({ "serverUrl": url })
        };
        let clock = ManualClock::at(0);
        let continuations = Arc::new(Continuations::default());
        let offers = continuations.requests().unwrap();
        let switch = Arc::new(AtomicBool::new(false));
        let place = Place {
            config: config.clone(),
            home: home.path(),
            clock: &clock,
        };
        let (runtime, events, thread) = open(&place, &switch, continuations, mcp).await;
        Self {
            server,
            runtime,
            events,
            offers,
            thread,
            runs: 0,
            config,
            clock,
            home,
        }
    }

    /// Holds the answer to the next request whose path ends so.
    fn stall(&self, ending: &'static str) {
        let stalls = self.server.stalls.lock();
        *stalls.unwrap_or_else(PoisonError::into_inner) = Some(ending);
    }

    async fn reached_stall(&self) {
        let reached = async {
            while !self.server.stalled.load(Ordering::Relaxed) {
                tokio::task::yield_now().await;
            }
        };
        let reached = tokio::time::timeout(Duration::from_secs(20), reached);
        reached.await.expect("the request never came");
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
async fn an_agent_on_a_server_of_the_persons_own_is_told_how_to_ask() {
    let mut second = Second::open().await;
    second.start("one").await;
    let calls = second.calls();
    let told = { calls.iter() }.find(|(call, _)| call.contains("/instructions/entries/"));
    let told = told.expect("instructions").1["value"]
        .as_str()
        .unwrap_or_default();
    assert!(told.contains(talia_agent_names::ASK_ANY), "{told}");
    assert!(!told.contains(talia_agent_names::WHOSE_TOOLS), "{told}");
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

#[tokio::test]
async fn a_thread_that_is_set_up_does_not_hold_up_another() {
    let second = Second::open().await;
    second.stall("/model");
    let turn = start_turn(&second.thread, 1, "one");
    let runtime = Arc::clone(&second.runtime);
    let hanging = tokio::spawn(async move { runtime.start_turn(turn).await });
    second.reached_stall().await;
    let other = second.runtime.ensure_thread(EnsureThread {
        thread_id: serde_json::from_value(json!("other")).unwrap(),
        title: None,
        model_selection: selection(),
        runtime_policy: policy(),
        provider_session_id: None,
        existing: None,
        force_new: false,
    });
    let other = tokio::time::timeout(Duration::from_secs(20), other);
    other.await.expect("the other thread waited").unwrap();
    hanging.abort();
}

#[tokio::test]
async fn an_answer_to_a_question_already_over_does_not_fail_the_turn() {
    let mut second = Second::open().await;
    second.start("one").await;
    second.execution("session.execution.started");
    let form = json!({
        "id": "frm_1", "sessionID": SESSION, "title": "Questions",
        "metadata": {"kind": "question"},
        "fields": [{"key": "q0", "title": "Color", "type": "string", "custom": true,
            "options": [{"value": "Red", "label": "Red"}]}],
    });
    second.push("form.created", json!({ "form": form }));
    let request = second
        .event(|event| match event {
            AdapterEvent::RuntimeRequestUpdated { request, .. } => Some(request.id.clone()),
            _ => None,
        })
        .await;
    let answer = RequestResponse {
        request_id: request,
        decision: None,
        feedback: None,
        answers: Some(json!({"q0": "Red"})),
    };
    second.runtime.respond_to_request(answer).await.unwrap();
    second.execution("session.execution.succeeded");
    assert!(matches!(
        second.ended().await,
        TerminalStatus::Completed { .. }
    ));
    assert_eq!(second.requests("/interrupt"), 0);
}

/// The rewind to before the first turn, whose record is what it left.
async fn rewind(second: &Second, turn: ProviderTurn) -> Result<(), talia_provider::AdapterError> {
    let checkpoint = CheckpointId::try_from("checkpoint".to_owned()).unwrap();
    let input = RollbackThread {
        provider_thread: second.thread.clone(),
        target: RollbackTarget::ThreadStart { checkpoint },
        turns: vec![turn],
    };
    second.runtime.rollback_thread(input).await.map(|_| ())
}

#[tokio::test]
async fn a_rewind_that_fails_is_cleared_before_the_next_prompt() {
    let mut second = Second::open().await;
    second.start("one").await;
    second.execution("session.execution.started");
    second.execution("session.execution.succeeded");
    let turn = second
        .event(|event| match event {
            AdapterEvent::TurnUpdated { turn, .. } => turn.completed_at.is_some().then_some(*turn),
            _ => None,
        })
        .await;

    second.server.reverts_fail.store(true, Ordering::Relaxed);
    assert!(rewind(&second, turn).await.is_err());
    assert_eq!(second.requests("/revert/stage"), 1);
    assert_eq!(second.requests("DELETE /api/session/ses_1/revert"), 1);
    second.server.reverts_fail.store(false, Ordering::Relaxed);

    // The next prompt would commit what is staged: it is cleared first, and
    // the execution that does that is waited for.
    second.runs += 1;
    let next = start_turn(&second.thread, second.runs, "two");
    let runtime = Arc::clone(&second.runtime);
    let cleared = async {
        while second.requests("DELETE /api/session/ses_1/revert") < 2 {
            tokio::task::yield_now().await;
        }
        assert_eq!(second.requests("/prompt"), 1);
        second.execution("session.execution.started");
        second.execution("session.execution.succeeded");
    };
    let both = async { tokio::join!(runtime.start_turn(next), cleared) };
    let both = tokio::time::timeout(Duration::from_secs(20), both);
    both.await.expect("the turn never started").0.unwrap();
    assert_eq!(second.requests("/prompt"), 2);
    second.execution("session.execution.started");
    second.execution("session.execution.succeeded");
    let ended = second.ended().await;
    assert!(
        matches!(ended, TerminalStatus::Completed { .. }),
        "{ended:?}"
    );
}

#[tokio::test]
async fn a_thread_that_still_works_is_not_rewound() {
    let mut second = Second::open().await;
    second.start("one").await;
    let turn = second
        .event(|event| match event {
            AdapterEvent::TurnUpdated { turn, .. } => Some(*turn),
            _ => None,
        })
        .await;
    let refused = rewind(&second, turn).await.unwrap_err();
    assert!(
        format!("{refused:?}").contains("still working"),
        "{refused:?}"
    );
    assert_eq!(second.requests("/revert/stage"), 0);
}

/// A turn whose execution runs.
async fn running(second: &mut Second) -> ProviderTurnId {
    second.start("one").await;
    let turn = second
        .event(|event| match event {
            AdapterEvent::TurnUpdated { turn, .. } => Some(turn.id),
            _ => None,
        })
        .await;
    second.execution("session.execution.started");
    second.said("first").await;
    turn
}

/// A message into it.
fn quick(second: &Second, turn: &ProviderTurnId) -> SteerTurn {
    let mut message = start_turn(&second.thread, 1, "and be quick").message;
    message.message_id = serde_json::from_value(json!("steer")).unwrap();
    SteerTurn {
        thread_id: serde_json::from_value(json!("thread")).unwrap(),
        run_id: serde_json::from_value(json!("run")).unwrap(),
        provider_thread: second.thread.clone(),
        provider_turn_id: turn.clone(),
        message,
        model_selection: None,
        app_context: Vec::new(),
        requeued_if_unread: false,
    }
}

/// A turn whose execution ended before the model read what was steered into
/// it, and the steer's inbox id.
async fn steered(second: &mut Second) -> (ProviderTurnId, String) {
    let turn = running(second).await;
    let inbox = format!("msg_t3_steer_{SESSION}:steer");
    let input = quick(second, &turn);
    second.runtime.steer_turn(input).await.unwrap();
    second.execution("session.execution.succeeded");
    (turn, inbox)
}

#[tokio::test]
async fn a_turn_stays_open_for_a_steer_that_was_not_read() {
    let mut second = Second::open().await;
    let (_, inbox) = steered(&mut second).await;
    let read = json!({"sessionID": SESSION, "inboxID": inbox});
    second.push("session.inbox.delivered", read);
    // No end came before the steer was said to be read.
    let status = second
        .event(|event| match event {
            AdapterEvent::SteerUpdated { status, .. } if status != SteerStatus::Pending => {
                Some(status)
            }
            AdapterEvent::TurnTerminal { .. } => panic!("the turn ended too early"),
            _ => None,
        })
        .await;
    assert_eq!(status, SteerStatus::Completed);
    second.execution("session.execution.started");
    second.execution("session.execution.succeeded");
    let ended = second.ended().await;
    assert!(
        matches!(ended, TerminalStatus::Completed { .. }),
        "{ended:?}"
    );
}

#[tokio::test]
async fn a_stop_between_two_executions_takes_the_steer_back() {
    let mut second = Second::open().await;
    let (turn, _) = steered(&mut second).await;
    second.said("after").await;
    second.server.idle.store(true, Ordering::Relaxed);
    let input = InterruptTurn {
        provider_thread: second.thread.clone(),
        provider_turn_id: turn,
        request_runtime_restart: false,
    };
    second.runtime.interrupt_turn(input).await.unwrap();
    let ended = second.ended().await;
    assert!(
        matches!(ended, TerminalStatus::Interrupted { .. }),
        "{ended:?}"
    );
    let cancelled = format!("DELETE /api/session/{SESSION}/inbox/");
    let calls = second.calls();
    assert!(calls.iter().any(|(call, _)| call.starts_with(&cancelled)));
}
