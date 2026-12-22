//! Signing in from the app: a thread's card (`provider.mcpSignIn.*`), and a held
//! sign-in that Settings → Tools keeps alive, against a fake server on this
//! machine.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;

use axum::Router;
use axum::extract::State;
use axum::http::{Method, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};
use talia_app::{Feature, Need, Registry, RpcError};
use talia_fold::Fold;
use talia_kernel::testing::FakeSession;
use talia_kernel::{EventSink, ReleaseReason, SessionError, Sessions, TurnHold, Write};
use talia_log::LogFeature;
use talia_mcp::McpSignInFeature;
use talia_model::{Event, ProviderSessionId, ProviderThread, ProviderThreadId, ThreadId};
use talia_provider::{
    AdapterError, AdapterEvents, McpSignIn, McpSignInError, OpenSession, SessionRuntime,
};
use talia_reads::ReadsFeature;
use talia_store::{Options, StateDir, Store};
use tempfile::TempDir;
use tokio::sync::oneshot;

use crate::support::World;

const NOW: &str = "2026-01-02T03:04:05.000Z";

struct Stack {
    store: Arc<Store>,
    sink: Mutex<Option<Need<dyn EventSink>>>,
    live: Arc<Live>,
}

/// The agent's own sign-in, as scripted: what it was asked, and what it answers
/// next.
#[derive(Default)]
struct Agent {
    asked: Mutex<Vec<String>>,
    next: Mutex<VecDeque<Result<Option<String>, McpSignInError>>>,
    /// What the next start waits for before it answers.
    hold: Mutex<Option<oneshot::Receiver<()>>>,
    /// Whether a reconnect never returns.
    stuck: AtomicBool,
}

impl Agent {
    fn answers(&self, answer: Result<Option<String>, McpSignInError>) {
        self.next.lock().unwrap().push_back(answer);
    }

    fn told(&self, what: String) -> Result<Option<String>, McpSignInError> {
        self.asked.lock().unwrap().push(what);
        self.next.lock().unwrap().pop_front().unwrap_or(Ok(None))
    }

    fn asked(&self) -> Vec<String> {
        std::mem::take(&mut *self.asked.lock().unwrap())
    }
}

#[async_trait]
impl McpSignIn for Agent {
    async fn start(
        &self,
        thread: &ProviderThread,
        server: &str,
    ) -> Result<Option<String>, McpSignInError> {
        let answer = self.told(format!("start {} {server}", thread.id));
        let held = self.hold.lock().unwrap().take();
        if let Some(held) = held {
            held.await.unwrap();
        }
        answer
    }

    async fn complete(
        &self,
        _thread: &ProviderThread,
        server: &str,
        callback_url: &str,
    ) -> Result<(), McpSignInError> {
        self.told(format!("complete {server} {callback_url}"))
            .map(drop)
    }

    async fn reconnect(
        &self,
        _thread: &ProviderThread,
        server: &str,
    ) -> Result<(), McpSignInError> {
        let answer = self.told(format!("reconnect {server}")).map(drop);
        if self.stuck.load(Ordering::Relaxed) {
            std::future::pending::<()>().await;
        }
        answer
    }
}

/// One live session, `ps-live`.
struct Live(Arc<dyn SessionRuntime>);

#[async_trait]
impl Sessions for Live {
    async fn open(&self, _: OpenSession) -> Result<Arc<dyn SessionRuntime>, SessionError> {
        panic!("a sign-in starts no session");
    }
    async fn get(&self, id: &ProviderSessionId) -> Option<Arc<dyn SessionRuntime>> {
        (id.as_str() == "ps-live").then(|| Arc::clone(&self.0))
    }
    async fn release(
        &self,
        _: &ProviderSessionId,
        _: ReleaseReason,
        _: Option<String>,
    ) -> Result<(), SessionError> {
        unreachable!()
    }
    async fn detach(
        &self,
        _: &ProviderSessionId,
        _: &ThreadId,
        _: Option<String>,
    ) -> Result<(), SessionError> {
        unreachable!()
    }
    async fn hold_for_turn(&self, _: &ProviderSessionId, _: &ProviderThreadId, _: u64) -> TurnHold {
        unreachable!()
    }
    async fn turn_events(
        &self,
        _: &ProviderSessionId,
        _: &[ProviderThreadId],
    ) -> Result<AdapterEvents, SessionError> {
        unreachable!()
    }
    async fn shutdown(&self) {}
}

fn live(agent: &Arc<Agent>) -> Live {
    let thread = serde_json::from_value(seed()[2]["payload"].clone()).unwrap();
    let capabilities = include_str!("../../../talia-claude/data/capabilities.json");
    let capabilities: Value = serde_json::from_str(capabilities).unwrap();
    let session = json!({
        "id": "ps-live", "driver": "claudeAgent", "providerInstanceId": "claudeAgent",
        "status": "ready", "cwd": "/w", "model": "claude-opus-5-5",
        "capabilities": capabilities, "createdAt": NOW, "updatedAt": NOW, "lastError": null,
    });
    let (session, _events, _) = FakeSession::new(serde_json::from_value(session).unwrap(), thread);
    Live(Arc::new(
        session.with_sign_in(Arc::clone(agent) as Arc<dyn McpSignIn>),
    ))
}

impl Feature for Stack {
    fn name(&self) -> &'static str {
        "stack"
    }
    fn register(&self, app: &mut Registry) {
        app.provides::<Store>(Arc::clone(&self.store));
        LogFeature.register(app);
        ReadsFeature.register(app);
        Fold.register(app);
        talia_engine::EngineFeature.register(app);
        McpSignInFeature::default().register(app);
        app.provides::<dyn Sessions>(Arc::clone(&self.live) as Arc<dyn Sessions>);
        *self.sink.lock().unwrap() = Some(app.needs());
    }
}

/// An MCP server that wants OAuth and gives tokens that are due at once. It
/// keeps the grant types it was asked for.
#[derive(Default)]
struct Fake {
    base: Mutex<String>,
    grants: Mutex<Vec<String>>,
}

async fn answer(State(fake): State<Arc<Fake>>, method: Method, uri: Uri, body: String) -> Response {
    let base = fake.base.lock().unwrap().clone();
    let json = |status: StatusCode, value: Value| {
        let kind = [(header::CONTENT_TYPE, "application/json")];
        (status, kind, value.to_string()).into_response()
    };
    match (method, uri.path()) {
        (Method::GET, "/.well-known/oauth-authorization-server") => json(
            StatusCode::OK,
            json!({
                "issuer": base,
                "authorization_endpoint": format!("{base}/authorize"),
                "token_endpoint": format!("{base}/token"),
                "registration_endpoint": format!("{base}/register"),
            }),
        ),
        (Method::POST, "/register") => json(StatusCode::CREATED, json!({ "client_id": "c" })),
        (Method::POST, "/token") => {
            let grant = url::form_urlencoded::parse(body.as_bytes())
                .find(|(name, _)| name == "grant_type")
                .map(|(_, value)| value.into_owned())
                .unwrap_or_default();
            fake.grants.lock().unwrap().push(grant);
            json(
                StatusCode::OK,
                json!({ "access_token": "t", "expires_in": 60, "refresh_token": "r" }),
            )
        }
        _ => json(StatusCode::NOT_FOUND, json!({})),
    }
}

struct Server {
    world: World,
    fake: Arc<Fake>,
    agent: Arc<Agent>,
    /// The fake server's address.
    url: String,
    directory: TempDir,
}

/// A thread of a Claude agent, the gateway on and one server that wants a
/// sign-in. The session of its provider thread `pt-1` has ended; that of `pt-2`
/// runs.
async fn server() -> Server {
    let fake = Arc::new(Fake::default());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    *fake.base.lock().unwrap() = base.clone();
    let app = Router::new().fallback(answer).with_state(Arc::clone(&fake));
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let directory = tempfile::tempdir().unwrap();
    std::fs::write(directory.path().join("environment-id"), "here\n").unwrap();
    let store = Store::open(Options::new(StateDir::new(directory.path())));
    let agent = Arc::new(Agent::default());
    let stack = Stack {
        store: Arc::new(store.await.unwrap()),
        sink: Mutex::default(),
        live: Arc::new(live(&agent)),
    };
    let world = World::stored(directory.path(), &stack);
    let transport = json!({ "type": "http", "url": format!("{base}/mcp") });
    world.set(json!({
        "mcpGatewayEnabled": true,
        "mcpServers": { "logs": { "enabled": true, "transport": transport } },
    }));
    let sink = stack.sink.lock().unwrap().take().unwrap();
    for event in seed() {
        let event: Event = serde_json::from_value(event).unwrap();
        let write = Write {
            events: vec![event],
            ..Write::default()
        };
        sink.get().write(write).await.unwrap();
    }
    Server {
        world,
        fake,
        agent,
        url: format!("{base}/mcp"),
        directory,
    }
}

fn seed() -> [Value; 3] {
    let thread = json!({
        "createdBy": "user", "creationSource": "web", "id": "thread-1", "projectId": "project-1",
        "title": "One", "providerInstanceId": "claudeAgent",
        "modelSelection": { "instanceId": "claudeAgent", "model": "claude-opus-5-5" },
        "runtimeMode": "full-access", "interactionMode": "default", "branch": null,
        "worktreePath": null, "activeProviderThreadId": "pt-1",
        "lineage": { "parentThreadId": null, "relationshipToParent": null, "rootThreadId": "thread-1" },
        "forkedFrom": null, "createdAt": NOW, "updatedAt": NOW, "archivedAt": null,
        "settledOverride": null, "settledAt": null, "deletedAt": null,
    });
    let provider_thread = json!({
        "id": "pt-1", "driver": "claudeAgent", "providerInstanceId": "claudeAgent",
        "providerSessionId": null, "appThreadId": "thread-1", "ownerNodeId": null,
        "nativeThreadRef": null, "nativeConversationHeadRef": null, "status": "idle",
        "firstRunOrdinal": 1, "lastRunOrdinal": 1, "handoffIds": [], "forkedFrom": null,
        "createdAt": NOW, "updatedAt": NOW,
    });
    let mut running = provider_thread.clone();
    running["id"] = json!("pt-2");
    running["providerSessionId"] = json!("ps-live");
    let event = |id: &str, kind: &str, payload: Value| {
        json!({
            "id": id, "type": kind, "threadId": "thread-1", "occurredAt": NOW,
            "payload": payload,
        })
    };
    [
        event("event:signin:1", "thread.created", thread),
        event("event:signin:2", "provider-thread.updated", provider_thread),
        event("event:signin:3", "provider-thread.updated", running),
    ]
}

/// The server a thread's card names.
fn card(provider_thread: &str) -> Value {
    json!({ "threadId": "thread-1", "providerThreadId": provider_thread, "server": "logs" })
}

fn with(mut input: Value, key: &str, value: &str) -> Value {
    input[key] = value.into();
    input
}

/// What the user's browser ends up at after approving.
fn approved(authorization: &str) -> String {
    let asked = url::Url::parse(authorization).unwrap();
    let param = |wanted: &str| {
        let found = asked.query_pairs().find(|(name, _)| name == wanted);
        found.unwrap().1.into_owned()
    };
    format!(
        "{}?code=the-code&state={}",
        param("redirect_uri"),
        param("state")
    )
}

fn detail(refused: Result<Value, RpcError>) -> String {
    let Err(RpcError::Fail(error)) = refused else {
        panic!("{refused:?}");
    };
    assert_eq!(error["_tag"], "ProviderMcpSignInError");
    assert_eq!(error["server"], "logs");
    error["detail"].as_str().unwrap().to_owned()
}

#[tokio::test]
async fn a_threads_card_signs_in_through_the_gateway() {
    let Server {
        world,
        fake,
        directory: _directory,
        ..
    } = server().await;
    let start = "provider.mcpSignIn.start";
    let complete = "provider.mcpSignIn.complete";

    let early = with(card("pt-1"), "callbackUrl", "http://127.0.0.1:1/callback");
    let refused = world.rpc(complete, early).await;
    assert_eq!(detail(refused), "Start the sign-in to logs again.");

    let started = world.rpc(start, card("pt-1")).await.unwrap();
    assert_eq!(started["signedInAt"], Value::Null);
    let pasted = approved(started["authorizationUrl"].as_str().unwrap());
    let finished = world.rpc(complete, with(card("pt-1"), "callbackUrl", &pasted));
    assert!(finished.await.unwrap()["signedInAt"].is_string());
    assert_eq!(*fake.grants.lock().unwrap(), ["authorization_code"]);

    // The token is due at once: the list asks for it, which renews it, and so
    // does the server after a restart.
    let listed = world.rpc("mcpGateway.servers", json!({})).await.unwrap();
    assert_eq!(listed["servers"][0]["signIn"], "signed-in");
    assert_eq!(
        *fake.grants.lock().unwrap(),
        ["authorization_code", "refresh_token"]
    );
}

#[tokio::test]
async fn a_card_this_server_cannot_serve_is_refused_in_upstreams_words() {
    let Server {
        world,
        directory: _directory,
        ..
    } = server().await;
    let start = "provider.mcpSignIn.start";
    // No such provider thread, so no session of it either.
    let ended = "The agent session has ended. Send a message, then sign in again.";
    assert_eq!(detail(world.rpc(start, card("pt-9")).await), ended);
    // With the gateway off the sign-in is the agent's own.
    world.set(json!({ "mcpGatewayEnabled": false }));
    assert_eq!(detail(world.rpc(start, card("pt-1")).await), ended);
}

#[tokio::test]
async fn an_agent_signs_in_what_this_server_does_not() {
    let server = server().await;
    let Server { world, agent, .. } = &server;
    let start = "provider.mcpSignIn.start";
    let complete = "provider.mcpSignIn.complete";
    world.set(json!({ "mcpGatewayEnabled": false }));
    let pasted = with(card("pt-2"), "callbackUrl", "localhost/cb?code=made-up");

    let early = world.rpc(complete, pasted.clone()).await;
    assert_eq!(detail(early), "Start the sign-in to logs again.");

    agent.answers(Ok(Some("https://id.invalid/authorize".to_owned())));
    let started = world.rpc(start, card("pt-2")).await.unwrap();
    assert_eq!(started["authorizationUrl"], "https://id.invalid/authorize");
    assert_eq!(started["signedInAt"], Value::Null);
    let finished = world.rpc(complete, pasted.clone()).await.unwrap();
    assert!(finished["signedInAt"].is_string());
    assert_eq!(
        agent.asked(),
        ["start pt-2 logs", "complete logs localhost/cb?code=made-up"]
    );

    // It is signed in already: there is no page.
    let started = world.rpc(start, card("pt-2")).await.unwrap();
    assert_eq!(started["authorizationUrl"], Value::Null);
    assert!(started["signedInAt"].is_string());

    // The agent's own line is read; what else goes wrong is not told.
    agent.answers(Err(McpSignInError::Refused("Claude said no.".to_owned())));
    let refused = world.rpc(complete, pasted.clone()).await;
    assert_eq!(detail(refused), "Claude said no.");
    let error = || {
        McpSignInError::Adapter(AdapterError::Protocol {
            driver: serde_json::from_value(json!("claudeAgent")).unwrap(),
            detail: "https://id.invalid/cb?code=made-up".to_owned(),
            reason: None,
            payload: None,
            cause: None,
        })
    };
    agent.answers(Err(error()));
    let failed = world.rpc(complete, pasted).await;
    assert_eq!(detail(failed), "Couldn't finish the sign-in to logs.");
    agent.answers(Err(error()));
    let failed = world.rpc(start, card("pt-2")).await;
    assert_eq!(detail(failed), "Couldn't start the sign-in to logs.");
}

#[tokio::test]
async fn an_agent_is_asked_when_this_server_cannot_and_reconnects_after_it_could() {
    let server = server().await;
    let Server { world, agent, .. } = &server;
    let start = "provider.mcpSignIn.start";
    let complete = "provider.mcpSignIn.complete";
    let gateway = |url: &str| {
        let transport = json!({ "type": "http", "url": url });
        json!({
            "mcpGatewayEnabled": true,
            "mcpServers": { "logs": { "enabled": true, "transport": transport } },
        })
    };

    // Nothing answers there, so this server has no sign-in to offer.
    world.set(gateway("http://127.0.0.1:1/mcp"));
    let ended = world.rpc(start, card("pt-1")).await;
    assert_eq!(detail(ended), "logs doesn't offer an OAuth sign-in.");
    agent.answers(Ok(Some("https://id.invalid/authorize".to_owned())));
    let started = world.rpc(start, card("pt-2")).await.unwrap();
    assert_eq!(started["authorizationUrl"], "https://id.invalid/authorize");
    assert_eq!(agent.asked(), ["start pt-2 logs"]);

    world.set(gateway(&server.url));
    let sign_in = async || {
        let started = world.rpc(start, card("pt-2")).await.unwrap();
        let pasted = approved(started["authorizationUrl"].as_str().unwrap());
        let finished = world.rpc(complete, with(card("pt-2"), "callbackUrl", &pasted));
        assert!(finished.await.unwrap()["signedInAt"].is_string());
    };
    sign_in().await;
    assert_eq!(agent.asked(), Vec::<String>::new());
    // With the agent sent here for the server, the running session connects it
    // again.
    let (_session, _lease) = world.sign_in("thread-1").await;
    sign_in().await;
    assert_eq!(agent.asked(), ["reconnect logs"]);
}

/// A sign-in in Settings, as `mcpGateway.signIn` does it.
async fn signed_in_from_settings(world: &World, agent: &Agent) {
    let input = json!({ "server": "logs" });
    let started = world.rpc("mcpGateway.signIn.start", input).await.unwrap();
    let pasted = approved(started["authorizationUrl"].as_str().unwrap());
    let input = json!({ "server": "logs", "callbackUrl": pasted });
    let finished = world.rpc("mcpGateway.signIn.complete", input);
    let limit = async {
        if agent.stuck.load(Ordering::Relaxed) {
            while agent.asked.lock().unwrap().is_empty() {
                tokio::task::yield_now().await;
            }
            world.clock.advance(Duration::from_secs(120)).await;
        }
    };
    let (finished, ()) = tokio::join!(finished, limit);
    assert!(finished.unwrap()["signedInAt"].is_string());
}

#[tokio::test]
async fn a_sign_in_in_settings_reconnects_a_running_session_and_does_not_wait_for_ever() {
    let server = server().await;
    let Server { world, agent, .. } = &server;
    // No session is sent here for the server yet.
    signed_in_from_settings(world, agent).await;
    assert_eq!(agent.asked(), Vec::<String>::new());
    let (_session, _lease) = world.sign_in("thread-1").await;
    signed_in_from_settings(world, agent).await;
    assert_eq!(agent.asked(), ["reconnect logs"]);
    agent.stuck.store(true, Ordering::Relaxed);
    signed_in_from_settings(world, agent).await;
    assert_eq!(agent.asked(), ["reconnect logs"]);
}

#[tokio::test]
async fn two_starts_of_one_card_run_one_after_the_other() {
    let server = server().await;
    let Server { world, agent, .. } = &server;
    world.set(json!({ "mcpGatewayEnabled": false }));
    let (release, held) = oneshot::channel();
    *agent.hold.lock().unwrap() = Some(held);
    agent.answers(Ok(Some("https://id.invalid/first".to_owned())));
    agent.answers(Ok(Some("https://id.invalid/second".to_owned())));
    let first = world.rpc("provider.mcpSignIn.start", card("pt-2"));
    let second = world.rpc("provider.mcpSignIn.start", card("pt-2"));
    let watch = async {
        while agent.asked.lock().unwrap().is_empty() {
            tokio::task::yield_now().await;
        }
        // As far as the second gets while the first is held.
        for _ in 0..1000 {
            tokio::task::yield_now().await;
        }
        assert_eq!(agent.asked(), ["start pt-2 logs"]);
        release.send(()).unwrap();
    };
    let (first, second, ()) = tokio::join!(first, second, watch);
    assert_eq!(
        first.unwrap()["authorizationUrl"],
        "https://id.invalid/first"
    );
    let second = second.unwrap();
    assert_eq!(second["authorizationUrl"], "https://id.invalid/second");
    assert_eq!(agent.asked(), ["start pt-2 logs"]);
}
