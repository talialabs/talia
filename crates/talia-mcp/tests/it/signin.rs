//! Signing in from the app: a thread's card (`provider.mcpSignIn.*`), and a held
//! sign-in that Settings → Tools keeps alive, against a fake server on this
//! machine.

use std::sync::{Arc, Mutex};

use axum::Router;
use axum::extract::State;
use axum::http::{Method, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};
use talia_app::{Feature, Need, Registry, RpcError};
use talia_fold::Fold;
use talia_kernel::{EventSink, Write};
use talia_log::LogFeature;
use talia_mcp::McpSignInFeature;
use talia_model::Event;
use talia_reads::ReadsFeature;
use talia_store::{Options, StateDir, Store};
use tempfile::TempDir;

use crate::support::World;

const NOW: &str = "2026-01-02T03:04:05.000Z";

struct Stack {
    store: Arc<Store>,
    sink: Mutex<Option<Need<dyn EventSink>>>,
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
    directory: TempDir,
}

/// A thread of a Claude agent whose session has ended, the gateway on and one
/// server that wants a sign-in.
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
    let stack = Stack {
        store: Arc::new(store.await.unwrap()),
        sink: Mutex::default(),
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
        directory,
    }
}

fn seed() -> [Value; 2] {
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
    let event = |id: &str, kind: &str, payload: Value| {
        json!({
            "id": id, "type": kind, "threadId": "thread-1", "occurredAt": NOW,
            "payload": payload,
        })
    };
    [
        event("event:signin:1", "thread.created", thread),
        event("event:signin:2", "provider-thread.updated", provider_thread),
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
