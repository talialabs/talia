//! The relay, answering what upstream's answered to the same requests, with a
//! made-up MCP server on this machine behind it.

use std::collections::BTreeSet;
use std::pin::pin;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use axum::Router;
use axum::body::{Body, to_bytes};
use axum::extract::{Request, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse as _, Response};
use futures_util::future::poll_immediate;
use futures_util::{StreamExt as _, stream};
use serde_json::{Map, Value, json};
use talia_app::{Feature, Registry, Want};
use talia_kernel::testing::id;
use talia_mcp::{McpGatewayRoutes, McpSignIns};
use talia_model::ThreadId;
use talia_provider::{McpServer, McpSession, Secret};
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

use crate::support::{Answer, CODEX, World, fixture};

/// The headers the recording kept of a request the server got.
const SENT: [&str; 10] = [
    "accept",
    "authorization",
    "content-type",
    "cookie",
    "last-event-id",
    "mcp-custom",
    "mcp-protocol-version",
    "mcp-session-id",
    "x-custom",
    "x-team",
];
/// And of an answer the agent got.
const ANSWERED: [&str; 6] = [
    "allow",
    "cache-control",
    "content-type",
    "mcp-session-id",
    "set-cookie",
    "www-authenticate",
];

/// What the made-up server got, and which tokens it turns down.
#[derive(Default)]
struct Server {
    hits: Mutex<Vec<Value>>,
    refused: Mutex<BTreeSet<String>>,
}

async fn answer(State(server): State<Arc<Server>>, request: Request) -> Response {
    let path = request.uri().path().to_owned();
    let mut headers = Map::new();
    for name in SENT {
        if let Some(value) = request.headers().get(name) {
            headers.insert(name.to_owned(), value.to_str().unwrap().into());
        }
    }
    let body = to_bytes(request.into_body(), usize::MAX).await.unwrap();
    let body = String::from_utf8(body.to_vec()).unwrap();
    let authorization = headers.get("authorization").and_then(Value::as_str);
    let token = authorization.unwrap_or_default().replace("Bearer ", "");
    server
        .hits
        .lock()
        .unwrap()
        .push(json!({ "path": path, "headers": headers, "body": body }));
    // Takes the request and never answers it.
    if path == "/hang" {
        return std::future::pending().await;
    }
    if path == "/moved" {
        return (StatusCode::FOUND, [(header::LOCATION, "/elsewhere")]).into_response();
    }
    let json = |status: StatusCode, value: Value| {
        let kind = [(header::CONTENT_TYPE, "application/json")];
        (status, kind, value.to_string()).into_response()
    };
    if path != "/mcp" {
        return json(StatusCode::NOT_FOUND, json!({}));
    }
    if server.refused.lock().unwrap().contains(&token) {
        return json(
            StatusCode::UNAUTHORIZED,
            json!({ "error": "invalid_token" }),
        );
    }
    let message: Value = serde_json::from_str(&body).unwrap();
    let id = &message["id"];
    let event = |value: Value| format!("event: message\ndata: {value}\n\n");
    match message["method"].as_str() {
        Some("tools/call") => {
            let progress = event(json!({
                "jsonrpc": "2.0", "method": "notifications/progress", "params": { "progress": 1 },
            }));
            let done = event(json!({
                "jsonrpc": "2.0", "id": id,
                "result": { "content": [{ "type": "text", "text": "done" }] },
            }));
            let first = stream::iter([Ok::<_, std::io::Error>(progress)]);
            let body = if message["params"]["name"] == "slow" {
                Body::from_stream(first.chain(stream::pending()))
            } else {
                Body::from_stream(first.chain(stream::iter([Ok(done)])))
            };
            ([(header::CONTENT_TYPE, "text/event-stream")], body).into_response()
        }
        Some("tools/list") => json(
            StatusCode::OK,
            json!({ "jsonrpc": "2.0", "id": id, "result": { "tools": [{
                "name": "echo", "description": "Echo the given text back.",
                "inputSchema": { "type": "object", "properties": { "text": { "type": "string" } } },
            }] } }),
        ),
        _ => {
            let value = json!({ "jsonrpc": "2.0", "id": id, "result": {
                "protocolVersion": "2025-06-18", "capabilities": { "tools": {} },
                "serverInfo": { "name": "mock-logs", "version": "1.0.0" },
            } });
            let mut response = json(StatusCode::OK, value);
            let headers = response.headers_mut();
            headers.insert("mcp-session-id", "upstream-session".parse().unwrap());
            headers.insert(header::SET_COOKIE, "upstream=1".parse().unwrap());
            response
        }
    }
}

/// Sign-ins to the servers named `logs` and `moved`: the token is `first`,
/// renewed once to `second`.
#[derive(Default)]
struct SignIns {
    renewed: Mutex<bool>,
    asked: Mutex<Vec<(String, String, bool)>>,
    reached: Mutex<BTreeSet<String>>,
    /// While set, looking for a sign-in waits for it, and says that it does.
    slow: Mutex<Option<CancellationToken>>,
    waiting: Mutex<bool>,
}

#[async_trait]
impl McpSignIns for SignIns {
    async fn holds_token(&self, server: &McpServer) -> bool {
        let slow = self.slow.lock().unwrap().clone();
        if let Some(slow) = slow {
            *self.waiting.lock().unwrap() = true;
            slow.cancelled().await;
        }
        matches!(server.name.as_str(), "logs" | "moved")
    }

    async fn offers_sign_in(&self, _server: &McpServer) -> bool {
        false
    }

    async fn access_token(&self, _server: &McpServer, refused: Option<&Secret>) -> Option<Secret> {
        let mut renewed = self.renewed.lock().unwrap();
        *renewed |= refused.is_some_and(|token| token.reveal() == "first");
        let token = if *renewed { "second" } else { "first" };
        Some(Secret::new(token))
    }

    async fn sign_in_required(&self, thread_id: &ThreadId, server: &str, handshake: bool) {
        let asked = (thread_id.to_string(), server.to_owned(), handshake);
        self.asked.lock().unwrap().push(asked);
    }

    async fn signed_in(&self, _thread_id: &ThreadId, server: &str) {
        self.reached.lock().unwrap().insert(server.to_owned());
    }
}

#[derive(Default)]
struct Services {
    sign_ins: Arc<SignIns>,
    routes: Mutex<Option<Want<dyn McpGatewayRoutes>>>,
}

impl Feature for Services {
    fn name(&self) -> &'static str {
        "sign-ins"
    }

    fn register(&self, app: &mut Registry) {
        app.provides::<dyn McpSignIns>(self.sign_ins.clone());
        *self.routes.lock().unwrap() = Some(app.wants::<dyn McpGatewayRoutes>());
    }
}

struct Setup {
    world: World,
    services: Services,
    server: Arc<Server>,
    base: String,
    settings: Value,
}

async fn setup() -> Setup {
    let server = Arc::new(Server::default());
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let router = Router::new()
        .fallback(answer)
        .with_state(Arc::clone(&server));
    tokio::spawn(async move { axum::serve(listener, router).await });
    let http = |path: &str, headers: Value| {
        json!({ "enabled": true, "transport": {
            "type": "http", "url": format!("{base}{path}"), "headers": headers,
        } })
    };
    let team = json!([{ "name": "X-Team", "value": "core", "sensitive": false }]);
    let mut logs = http("/mcp", team.clone());
    logs["transport"]["oauth"] = json!({
        "clientId": "registered", "clientSecret": { "value": "client-secret", "sensitive": true },
    });
    let mut moved = logs.clone();
    moved["transport"]["url"] = format!("{base}/moved").into();
    let settings = json!({ "mcpGatewayEnabled": true, "mcpServers": {
        "docs": http("/mcp", json!([])),
        "files": { "enabled": true, "transport": {
            "type": "stdio", "command": "files-mcp", "args": [], "env": [],
        } },
        "logs": logs,
        "moved": moved,
    } });
    let services = Services::default();
    let world = World::beside(&services);
    world.set(settings.clone());
    Setup {
        world,
        services,
        server,
        base,
        settings,
    }
}

fn request(method: &str, path: &str, headers: &Value, body: String) -> axum::http::Request<Body> {
    let mut request = axum::http::Request::builder().method(method).uri(path);
    for (name, value) in headers.as_object().unwrap() {
        request = request.header(name, value.as_str().unwrap());
    }
    request.body(Body::from(body)).unwrap()
}

/// The status, the headers and the text, as the recording holds them.
async fn read(answer: Answer) -> (u16, Value, String) {
    let mut headers = Map::new();
    for name in ANSWERED {
        if let Some(value) = answer.headers.get(name) {
            headers.insert(name.to_owned(), value.to_str().unwrap().into());
        }
    }
    let status = answer.status.as_u16();
    (status, headers.into(), answer.text().await)
}

#[tokio::test]
async fn answers_what_upstream_answered() {
    let setup = setup().await;
    let world = &setup.world;
    // Another thread, whose agent was never pointed here.
    let mut off = setup.settings.clone();
    off["mcpGatewayEnabled"] = json!(false);
    world.set(off.clone());
    let (other, _other) = world.sign_in("thread-codex").await;
    world.set(setup.settings.clone());
    let (session, _lease) = world.sign_in("thread-claude").await;
    let ours = session.authorization.reveal().to_owned();

    let recorded = fixture("gateway.json");
    let here = |value: &Value| -> Value {
        let text = value.to_string();
        let text = text
            .replace("{upstream}", &setup.base)
            .replace("Bearer session-a\"", &format!("{ours}\""));
        serde_json::from_str(&text).unwrap()
    };
    for routed in recorded["routed"].as_array().unwrap() {
        let name = &routed["name"];
        let given = session.tools.servers.iter().find(|it| *name == it.name);
        let given = serde_json::to_value(&given.expect("given").transport).unwrap();
        assert_eq!(given, here(&routed["transport"]), "{name}");
    }

    for case in recorded["answers"].as_array().unwrap() {
        let label = case["label"].as_str().unwrap();
        // The recording's registry still knows a credential it has replaced;
        // here such a one is gone, as an unknown one is.
        if label == "a replaced credential" {
            continue;
        }
        let mut headers = here(&case["headers"]);
        if headers["authorization"] == "Bearer session-b" {
            headers["authorization"] = other.authorization.reveal().into();
        }
        let body = match &case["body"] {
            Value::Object(large) => "x".repeat(large["bytes"].as_u64().unwrap() as usize),
            body => body.as_str().unwrap_or_default().to_owned(),
        };
        match label {
            "a refused token is renewed" => {
                setup.server.refused.lock().unwrap().insert("first".into());
            }
            "a sign-in that is over" => {
                setup.server.refused.lock().unwrap().insert("second".into());
            }
            _ => {}
        }
        world.set(match case["off"] == true {
            true => off.clone(),
            false => setup.settings.clone(),
        });
        setup.server.hits.lock().unwrap().clear();
        let method = case["method"].as_str().unwrap();
        let path = case["path"].as_str().unwrap();
        let answer = world.relay(request(method, path, &headers, body)).await;
        let (status, headers, text) = read(answer).await;
        assert_eq!(json!(status), case["status"], "{label}");
        assert_eq!(headers, case["answer"], "{label}");
        assert_eq!(json!(text), case["text"], "{label}");
        let hits = setup.server.hits.lock().unwrap().clone();
        assert_eq!(Value::Array(hits), case["sent"], "{label}");
    }

    let sign_ins = &setup.services.sign_ins;
    let asked = sign_ins.asked.lock().unwrap().clone();
    let claude = ("thread-claude".to_owned(), "logs".to_owned(), false);
    assert_eq!(asked, [claude]);
    let reached = sign_ins.reached.lock().unwrap().clone();
    assert_eq!(reached, BTreeSet::from(["logs".to_owned()]));
}

#[tokio::test]
async fn a_flood_without_a_credential_is_one_line() {
    let log: Arc<Mutex<Vec<u8>>> = Arc::default();
    let file = Arc::clone(&log);
    let written = tracing_subscriber::fmt()
        .with_ansi(false)
        .with_writer(move || Shared(Arc::clone(&file)));
    let _log = tracing::subscriber::set_default(written.finish());
    let setup = setup().await;
    for _ in 0..100 {
        let asked = request("POST", "/mcp/up/logs", &json!({}), String::new());
        let answer = setup.world.relay(asked).await;
        assert_eq!(answer.status, StatusCode::UNAUTHORIZED);
    }
    let text = String::from_utf8(log.lock().unwrap().clone()).unwrap();
    let refused = "The gateway refused requests without a credential.";
    assert_eq!(text.matches(refused).count(), 1, "{text}");
}

/// A log that a test reads.
struct Shared(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for Shared {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[tokio::test]
async fn an_open_stream_ends_with_its_route() {
    let setup = setup().await;
    let world = &setup.world;
    let body = json!({
        "jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": { "name": "slow" },
    });
    for end in ["the sign-in", "the thread"] {
        let (session, _lease) = world.sign_in("thread-claude").await;
        let headers = json!({ "authorization": session.authorization.reveal() });
        let asked = request("POST", "/mcp/up/logs", &headers, body.to_string());
        let answer = world.relay(asked).await;
        assert_eq!(answer.status, StatusCode::OK, "{end}");
        let mut events = answer.body.into_data_stream();
        let first = events.next().await.expect("an event").unwrap();
        assert!(first.starts_with(b"event: message"), "{end}");
        if end == "the sign-in" {
            let routes = setup.services.routes.lock().unwrap();
            let routes = routes.as_ref().and_then(Want::get).expect("provided");
            routes.server_changed("logs");
        } else {
            let thread = serde_json::from_value(json!("thread-claude")).unwrap();
            world.credentials.revoke_thread(&thread).await;
        }
        assert!(events.next().await.is_none(), "{end}");
    }
}

/// The body of a call that is answered by a stream which then goes quiet.
fn slow_call() -> String {
    let call = json!({
        "jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": { "name": "slow" },
    });
    call.to_string()
}

fn as_agent(session: &McpSession) -> Value {
    json!({ "authorization": session.authorization.reveal() })
}

async fn status(world: &World, session: &McpSession) -> StatusCode {
    let body = json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {} });
    let asked = request("POST", "/mcp/up/logs", &as_agent(session), body.to_string());
    world.relay(asked).await.status
}

#[tokio::test]
async fn a_thread_that_left_has_no_routes_until_it_is_back() {
    let setup = setup().await;
    let world = &setup.world;
    let (session, lease) = world.sign_in("thread-claude").await;
    let (_, second) = world.sign_in("thread-claude").await;
    // Another session of the thread holds the credential.
    lease.end_routes();
    assert_eq!(status(world, &session).await, StatusCode::OK);
    drop(second);
    lease.end_routes();
    assert_eq!(status(world, &session).await, StatusCode::NOT_FOUND);
    // The credential itself stays.
    assert!(world.takes(&session).await);
    let _third = world.sign_in("thread-claude").await;
    assert_eq!(status(world, &session).await, StatusCode::OK);
}

#[tokio::test]
async fn a_replaced_credentials_routes_end_before_the_new_ones_are_made() {
    let setup = setup().await;
    let world = &setup.world;
    let (session, _lease) = world.sign_in("thread-claude").await;
    let asked = request("POST", "/mcp/up/logs", &as_agent(&session), slow_call());
    let mut events = world.relay(asked).await.body.into_data_stream();
    events.next().await.expect("an event").unwrap();
    // Looking for the sign-ins of the next session takes its time.
    let slow = CancellationToken::new();
    *setup.services.sign_ins.slow.lock().unwrap() = Some(slow.clone());
    let (thread, instance) = (id("thread-claude"), id(CODEX));
    let mut preparing = pin!(world.credentials.prepare(&thread, &instance));
    while !*setup.services.sign_ins.waiting.lock().unwrap() {
        assert!(poll_immediate(preparing.as_mut()).await.is_none());
    }
    let ended = poll_immediate(events.next()).await;
    assert!(matches!(ended, Some(None)), "still open");
    slow.cancel();
    let _new = preparing.await;
}

#[tokio::test]
async fn a_server_that_never_answers_is_given_up_on() {
    let setup = setup().await;
    let world = &setup.world;
    let mut settings = setup.settings.clone();
    settings["mcpServers"]["logs"]["transport"]["url"] = format!("{}/hang", setup.base).into();
    world.set(settings);
    let (session, _lease) = world.sign_in("thread-claude").await;
    let mut answer = pin!(status(world, &session));
    while setup.server.hits.lock().unwrap().is_empty() {
        assert!(poll_immediate(answer.as_mut()).await.is_none());
        tokio::task::yield_now().await;
    }
    world.clock.advance(Duration::from_secs(299)).await;
    assert!(poll_immediate(answer.as_mut()).await.is_none());
    world.clock.advance(Duration::from_secs(1)).await;
    assert_eq!(answer.await, StatusCode::BAD_GATEWAY);
}

#[tokio::test]
async fn a_stream_that_goes_quiet_is_broken_off() {
    let setup = setup().await;
    let world = &setup.world;
    let (session, _lease) = world.sign_in("thread-claude").await;
    let asked = request("POST", "/mcp/up/logs", &as_agent(&session), slow_call());
    let mut events = world.relay(asked).await.body.into_data_stream();
    events.next().await.expect("an event").unwrap();
    {
        let mut next = pin!(events.next());
        assert!(poll_immediate(next.as_mut()).await.is_none());
        world.clock.advance(Duration::from_secs(299)).await;
        assert!(poll_immediate(next.as_mut()).await.is_none());
        world.clock.advance(Duration::from_secs(1)).await;
        assert!(next.await.expect("it says so").is_err());
    }
    assert!(events.next().await.is_none());
}
