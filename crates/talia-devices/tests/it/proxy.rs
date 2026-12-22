//! What the hub proxy answers, and what of a request reaches the hub, against
//! upstream's on the requests of `proxy-cases.json`. Then what only a real
//! connection shows: sockets and pictures that end with the session.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use axum::Router;
use axum::body::{Body, Bytes, to_bytes};
use axum::extract::Request;
use axum::extract::ws::{Message as HubSide, WebSocket, WebSocketUpgrade};
use axum::http::header::{self, HeaderMap};
use axum::response::Response;
use axum::routing::any;
use futures_util::{SinkExt as _, StreamExt as _};
use serde_json::{Map, Value, json};
use talia_devices::{
    Availability, Deps, DeviceError, DeviceHost, DeviceOperations, DeviceService, Flags,
    HostDevice, HostError, HostKind, HostRun, HostSummary, Http, HubEndpoint, HubProxy, Listing,
    OnPhase, OpenContext, Platform, Ran, Ready, RunOptions, Settings,
};
use talia_prims::{SeededRandom, SystemClock, Uuids};
use tokio::time::timeout;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest as _;

use crate::fakes::{Sessions, lock};

const CASES: &str = include_str!("../upstream/proxy-cases.json");
const EXPECTED: &str = include_str!("../expected/proxy.json");
/// Longer than any answer takes; reaching it is a failure.
const PATIENCE: Duration = Duration::from_secs(20);

/// A PNG of empty chunks, as `proxy.mjs` makes it.
fn png() -> Vec<u8> {
    let mut png = vec![137, 80, 78, 71, 13, 10, 26, 10];
    for (name, length) in [("IHDR", 13_u8), ("IEND", 0)] {
        png.extend([0, 0, 0, length]);
        png.extend(name.bytes());
        png.extend(std::iter::repeat_n(0, usize::from(length) + 4));
    }
    png
}

struct Phone;

#[async_trait]
impl DeviceOperations for Phone {
    async fn list(&self) -> Result<Listing, DeviceError> {
        Ok(Listing {
            devices: vec![HostDevice {
                id: "udid-1".to_owned(),
                name: "Phone".to_owned(),
                version: "27.0".to_owned(),
                platform: Platform::Ios,
                booted: true,
                physical: false,
            }],
            ..Listing::default()
        })
    }

    async fn boot(&self, _: &HostDevice, _: &OpenContext) -> Result<String, DeviceError> {
        unreachable!("the proxy boots nothing")
    }

    async fn attach(&self, _: &HostDevice) -> Result<(), DeviceError> {
        unreachable!("the proxy attaches nothing")
    }

    async fn shutdown(&self, _: &str, _: Platform) -> Result<(), DeviceError> {
        unreachable!("the proxy shuts nothing down")
    }

    async fn screenshot(&self, _: &HostDevice) -> Result<Vec<u8>, DeviceError> {
        Ok(png())
    }
}

#[async_trait]
impl HostRun for Phone {
    async fn run(&self, _: &str, _: &[&str], _: RunOptions) -> Ran {
        unreachable!("the proxy runs nothing")
    }
}

/// The one host, whose hub is where `origin` says; nowhere when it is stopped.
struct Host {
    origin: Mutex<Option<String>>,
    /// The hub's process has exited, its record not yet replaced.
    exited: AtomicBool,
}

impl Host {
    fn ready(&self) -> Option<Ready> {
        lock(&self.origin).clone().map(|origin| Ready {
            node_path: "node".to_owned(),
            release_agent_session: None,
            hub: HubEndpoint {
                origin,
                token: Some("hub-token".to_owned()),
            },
            devices: Arc::new(Phone),
            run: Arc::new(Phone),
            helpers: Default::default(),
            upstream: None,
        })
    }
}

#[async_trait]
impl DeviceHost for Host {
    fn id(&self) -> &str {
        "local"
    }

    fn label(&self) -> &str {
        "This machine"
    }

    async fn summary(&self) -> HostSummary {
        HostSummary {
            id: "local".to_owned(),
            label: "This machine".to_owned(),
            platforms: vec![self.platform_availability(Platform::Ios).await],
            tools: None,
            tool_inspection_error: None,
            hub_installed: true,
            agent_device_installed: true,
            kind: HostKind::Local,
        }
    }

    async fn platform_availability(&self, platform: Platform) -> Availability {
        Availability {
            platform,
            available: true,
            reason: None,
        }
    }

    async fn ensure_ready(&self, _: OnPhase) -> Result<Ready, HostError> {
        self.ready()
            .ok_or_else(|| HostError::step("local", "start"))
    }

    async fn ensure_agent_ready(&self, _: OnPhase) -> Result<talia_devices::AgentReady, HostError> {
        unreachable!("the proxy starts no agent tools")
    }

    async fn current(&self) -> Option<Ready> {
        self.ready()
    }

    fn hub_running(&self) -> bool {
        !self.exited.load(Ordering::SeqCst)
    }

    async fn stop_agent(&self) {}

    async fn stop(&self) {}
}

struct Enabled;

#[async_trait]
impl Settings for Enabled {
    fn flags(&self) -> Flags {
        Flags {
            enabled: true,
            agent_access_enabled: false,
            onboarding_completed: true,
        }
    }

    async fn update(&self, _: Value) -> Result<(), String> {
        unreachable!("the proxy changes no setting")
    }
}

/// What the hub received, and how it answers the next request.
#[derive(Default)]
struct Hub {
    answer: Mutex<Value>,
    reached: Mutex<Option<Value>>,
    /// The socket's messages and the protocols and credential it came with.
    socket: Mutex<Vec<String>>,
}

fn shown(headers: &HeaderMap) -> Map<String, Value> {
    headers
        .iter()
        .filter(|(name, _)| {
            ![
                header::HOST,
                header::CONTENT_LENGTH,
                header::ACCEPT_ENCODING,
            ]
            .contains(name)
        })
        .map(|(name, value)| {
            let value = String::from_utf8_lossy(value.as_bytes()).into_owned();
            (name.as_str().to_owned(), Value::String(value))
        })
        .collect()
}

fn latin1(bytes: &[u8]) -> String {
    bytes.iter().map(|&byte| char::from(byte)).collect()
}

/// A picture part that says its own length.
const PART: &str = "--f\r\nContent-Type: image/jpeg\r\nContent-Length: 4\r\n\r\njpeg\r\n";

async fn hub_socket(hub: Arc<Hub>, mut socket: WebSocket) {
    while let Some(Ok(message)) = socket.next().await {
        let answer = match message {
            HubSide::Text(text) if text.as_str() == "bye" => break,
            HubSide::Text(text) => {
                lock(&hub.socket).push(text.to_string());
                HubSide::Text(format!("hub saw {text}").into())
            }
            HubSide::Binary(data) => HubSide::Binary(data),
            _ => continue,
        };
        if socket.send(answer).await.is_err() {
            break;
        }
    }
    lock(&hub.socket).push("closed".to_owned());
}

async fn hub_answer(hub: Arc<Hub>, request: Request) -> Response {
    let (mut parts, body) = request.into_parts();
    if parts.headers.contains_key(header::UPGRADE) {
        let header = |name: header::HeaderName| {
            let value = parts.headers.get(name);
            value
                .and_then(|value| value.to_str().ok())
                .unwrap_or("-")
                .to_owned()
        };
        lock(&hub.socket).push(format!(
            "{} {} {}",
            header(header::AUTHORIZATION),
            header(header::SEC_WEBSOCKET_PROTOCOL),
            parts.uri
        ));
        use axum::extract::FromRequestParts as _;
        return match WebSocketUpgrade::from_request_parts(&mut parts, &()).await {
            Ok(upgrade) => upgrade.on_upgrade(move |socket| hub_socket(hub, socket)),
            Err(refused) => axum::response::IntoResponse::into_response(refused),
        };
    }
    let body = to_bytes(body, 1 << 20).await.unwrap_or_default();
    *lock(&hub.reached) = Some(json!({
        "method": parts.method.as_str(),
        "url": format!("http://hub.test{}", parts.uri),
        "headers": shown(&parts.headers),
        "body": latin1(&body),
    }));
    if parts.uri.path().ends_with("stream.mjpeg") {
        // One part, and then a screen that does not change.
        let stream = futures_util::stream::once(async { Ok::<_, std::io::Error>(PART) })
            .chain(futures_util::stream::pending());
        let mut response = Response::new(Body::from_stream(stream));
        response.headers_mut().insert(
            header::CONTENT_TYPE,
            header::HeaderValue::from_static("multipart/x-mixed-replace; boundary=f"),
        );
        return response;
    }
    let answer = lock(&hub.answer).clone();
    let (status, headers, text) = match &answer {
        Value::Null => (
            200,
            json!({ "content-type": "text/plain" }),
            "frame".to_owned(),
        ),
        answer => (
            answer["status"].as_u64().unwrap_or(200),
            answer["headers"].clone(),
            answer["body"].as_str().unwrap_or_default().to_owned(),
        ),
    };
    let mut response = Response::builder().status(u16::try_from(status).unwrap_or(200));
    for (name, value) in headers.as_object().into_iter().flatten() {
        response = response.header(name, value.as_str().unwrap_or_default());
    }
    response.body(Body::from(text)).unwrap_or_default()
}

async fn serve(app: Router) -> anyhow::Result<(u16, tokio::task::JoinHandle<()>)> {
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await?;
    let port = listener.local_addr()?.port();
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    Ok((port, server))
}

struct Fixture {
    hub: Arc<Hub>,
    host: Arc<Host>,
    origin: String,
    sessions: Arc<Sessions>,
    proxy: Arc<HubProxy>,
    server: tokio::task::JoinHandle<()>,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.server.abort();
    }
}

async fn fixture() -> anyhow::Result<Fixture> {
    let hub = Arc::new(Hub::default());
    let fake = Router::new().fallback({
        let hub = hub.clone();
        move |request| hub_answer(hub.clone(), request)
    });
    let (port, server) = serve(fake).await?;
    let origin = format!("http://127.0.0.1:{port}");
    let host = Arc::new(Host {
        origin: Mutex::new(Some(origin.clone())),
        exited: AtomicBool::new(false),
    });
    let clock = Arc::new(SystemClock::new());
    let random = Arc::new(SeededRandom::from_text("proxy"));
    let devices = DeviceService::new(Deps {
        settings: Arc::new(Enabled),
        clock: clock.clone(),
        hosts: vec![host.clone()],
        installer: None,
        launchers: None,
    })
    .await;
    let sessions = Arc::new(Sessions::default());
    let proxy = Arc::new(HubProxy {
        devices,
        auth: sessions.clone(),
        uuids: Arc::new(Uuids::new(random, clock)),
        http: Http::default(),
    });
    Ok(Fixture {
        hub,
        host,
        origin,
        sessions,
        proxy,
        server,
    })
}

/// A port nothing listens on.
fn closed_origin() -> anyhow::Result<String> {
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0))?;
    Ok(format!("http://{}", listener.local_addr()?))
}

#[tokio::test]
async fn answers_and_passes_on_what_upstream_does() -> anyhow::Result<()> {
    let fixture = fixture().await?;
    let cases: Vec<Value> = serde_json::from_str(CASES)?;
    let expected: Vec<Value> = serde_json::from_str(EXPECTED)?;
    assert_eq!(cases.len(), expected.len(), "record the proxy again");
    for (case, want) in cases.iter().zip(&expected) {
        let name = case["name"].as_str().unwrap_or_default();
        let unreachable = case["hub"]["fail"] == true;
        *lock(&fixture.host.origin) = match name {
            "not running" => None,
            _ if unreachable => Some(closed_origin()?),
            _ => Some(fixture.origin.clone()),
        };
        *lock(&fixture.hub.answer) = case["hub"].clone();
        *lock(&fixture.hub.reached) = None;

        let path = case["path"].as_str().unwrap_or_default();
        let mut request = Request::builder()
            .method(case["method"].as_str().unwrap_or_default())
            .uri(format!("/api/device-hub{}", path.replace("TICKET", "good")));
        for (name, value) in case["headers"].as_object().into_iter().flatten() {
            request = request.header(name, value.as_str().unwrap_or_default());
        }
        if let Some(token @ ("read" | "operate")) = case["auth"].as_str() {
            request = request.header(header::AUTHORIZATION, format!("Bearer {token}"));
        }
        let body = match case["body"].as_str() {
            Some(text) => {
                // What a `Request` with a string as its body says by itself.
                if case["headers"]["content-type"].is_null() {
                    request = request.header(header::CONTENT_TYPE, "text/plain;charset=UTF-8");
                }
                Body::from(text.to_owned())
            }
            None => Body::empty(),
        };
        let response = timeout(PATIENCE, fixture.proxy.handle(request.body(body)?)).await?;

        assert_eq!(
            u64::from(response.status().as_u16()),
            want["status"].as_u64().unwrap_or_default(),
            "{name}: status"
        );
        // What the server's own authentication says is its own business.
        if response.status() == 401 {
            continue;
        }
        let headers: Map<String, Value> = [
            "content-type",
            "cache-control",
            "x-content-type-options",
            "content-security-policy",
            "set-cookie",
            "clear-site-data",
            "x-hub",
        ]
        .into_iter()
        .filter_map(|name| {
            let value = response.headers().get(name)?;
            Some((name.to_owned(), json!(value.to_str().ok()?)))
        })
        .collect();
        assert_eq!(Value::Object(headers), want["headers"], "{name}: headers");
        let refused = response.status() == 403;
        let bytes: Bytes = timeout(PATIENCE, to_bytes(response.into_body(), 1 << 20)).await??;
        let mut body = latin1(&bytes);
        if refused {
            let mut parsed: Value = serde_json::from_str(&body)?;
            parsed["traceId"] = json!("<trace>");
            body = parsed.to_string();
        }
        assert_eq!(
            body,
            want["body"].as_str().unwrap_or_default(),
            "{name}: body"
        );
        let mut reached = lock(&fixture.hub.reached).take().unwrap_or_default();
        if let Some(origin) = reached.pointer_mut("/headers/origin")
            && *origin == *fixture.origin
        {
            *origin = json!("http://hub.test");
        }
        if !unreachable {
            assert_eq!(reached, want["reached"], "{name}: what reached the hub");
        }
    }
    Ok(())
}

async fn front(fixture: &Fixture) -> anyhow::Result<(u16, tokio::task::JoinHandle<()>)> {
    let proxy = fixture.proxy.clone();
    serve(Router::new().route(
        "/api/device-hub/{*rest}",
        any(move |request: Request| {
            let proxy = proxy.clone();
            async move { proxy.handle(request).await }
        }),
    ))
    .await
}

#[tokio::test]
async fn a_socket_is_passed_both_ways_until_the_session_ends() -> anyhow::Result<()> {
    let fixture = fixture().await?;
    let (port, server) = front(&fixture).await?;
    let mut request =
        format!("ws://127.0.0.1:{port}/api/device-hub/vendor/serve-emu/ws?hostId=local&device=x")
            .into_client_request()?;
    let headers = request.headers_mut();
    headers.insert(header::AUTHORIZATION, "Bearer operate".parse()?);
    headers.insert(header::SEC_WEBSOCKET_PROTOCOL, "first, second".parse()?);
    let (mut client, answered) =
        timeout(PATIENCE, tokio_tungstenite::connect_async(request)).await??;
    assert_eq!(
        answered.headers().get(header::SEC_WEBSOCKET_PROTOCOL),
        Some(&"first".parse()?)
    );

    client.send(Message::text("tap")).await?;
    let back = timeout(PATIENCE, client.next()).await?;
    assert_eq!(
        back.and_then(Result::ok),
        Some(Message::text("hub saw tap"))
    );
    client.send(Message::binary(vec![1, 2, 3])).await?;
    let back = timeout(PATIENCE, client.next()).await?;
    assert_eq!(
        back.and_then(Result::ok),
        Some(Message::binary(vec![1, 2, 3]))
    );

    fixture.sessions.ended.cancel();
    // The socket is dropped, with or without a closing handshake.
    let end = timeout(PATIENCE, client.next()).await?;
    assert!(
        !matches!(end, Some(Ok(Message::Text(_) | Message::Binary(_)))),
        "{end:?}"
    );
    timeout(PATIENCE, async {
        while lock(&fixture.hub.socket)
            .last()
            .is_none_or(|last| last != "closed")
        {
            tokio::task::yield_now().await;
        }
    })
    .await?;
    // The hub got its own token and nothing of the client's.
    assert_eq!(
        *lock(&fixture.hub.socket),
        [
            "Bearer hub-token - /vendor/serve-emu/ws?device=x",
            "tap",
            "closed"
        ]
    );
    server.abort();
    Ok(())
}

#[tokio::test]
async fn a_still_picture_is_repeated_and_ends_with_the_session() -> anyhow::Result<()> {
    let fixture = fixture().await?;
    let request = Request::builder()
        .uri("/api/device-hub/vendor/serve-sim/helper/udid-1/stream.mjpeg?wsTicket=good")
        .body(Body::empty())?;
    let response = timeout(PATIENCE, fixture.proxy.handle(request)).await?;
    assert_eq!(response.status(), 200);
    let mut stream = response.into_body().into_data_stream();
    let mut read = Vec::new();
    while read.len() < 2 * PART.len() {
        let chunk = timeout(PATIENCE, stream.next()).await?;
        read.extend(chunk.ok_or_else(|| anyhow::anyhow!("the picture ended"))??);
    }
    assert_eq!(latin1(&read), PART.repeat(2));
    fixture.sessions.ended.cancel();
    let end = timeout(PATIENCE, stream.next()).await?;
    assert!(end.is_none(), "{end:?}");
    Ok(())
}

/// What the proxy answers a reader's `method` on `path`.
async fn asked(fixture: &Fixture, method: &str, path: &str) -> anyhow::Result<Response> {
    let request = Request::builder()
        .method(method)
        .uri(format!("/api/device-hub{path}"))
        .header(header::AUTHORIZATION, "Bearer read")
        .body(Body::empty())?;
    Ok(timeout(PATIENCE, fixture.proxy.handle(request)).await?)
}

/// serve-sim's settings name the hub's token, which runs commands through the
/// hub for whoever has it. Upstream passes it on.
#[tokio::test]
async fn the_hubs_token_reaches_no_browser() -> anyhow::Result<()> {
    let fixture = fixture().await?;
    let settings = json!({
        "device": "udid-1",
        "execToken": "hub-token",
        "streams": [{ "execToken": "hub-token", "port": 1 }],
        "last": true,
    });
    *lock(&fixture.hub.answer) = json!({
        "headers": { "content-type": "application/json", "x-echo": "Bearer hub-token" },
        "body": settings.to_string(),
    });
    let answer = asked(&fixture, "GET", "/vendor/serve-sim/api?hostId=local").await?;
    assert_eq!(answer.status(), 200);
    for (name, value) in answer.headers() {
        assert!(!value.to_str()?.contains("hub-token"), "{name}");
    }
    let body = to_bytes(answer.into_body(), 1 << 20).await?;
    assert_eq!(
        String::from_utf8_lossy(&body),
        r#"{"device":"udid-1","streams":[{"port":1}],"last":true}"#
    );
    // What cannot be shown to lack it is not passed on at all.
    for unreadable in [
        json!({ "headers": {}, "body": "token=hub-token" }),
        json!({ "headers": {}, "body": r#"{"other":"hub-token"}"# }),
        json!({ "headers": { "content-encoding": "gzip" }, "body": "packed" }),
    ] {
        *lock(&fixture.hub.answer) = unreadable;
        let answer = asked(&fixture, "GET", "/vendor/serve-sim/api").await?;
        assert_eq!(answer.status(), 500);
        let body = to_bytes(answer.into_body(), 1 << 20).await?;
        assert!(body.is_empty());
    }
    Ok(())
}

#[tokio::test]
async fn a_hub_that_exited_and_a_method_nobody_has_are_refused() -> anyhow::Result<()> {
    let fixture = fixture().await?;
    let path = "/vendor/serve-sim/api/screenshot";
    assert_eq!(asked(&fixture, "PURGE", path).await?.status(), 405);
    fixture.host.exited.store(true, Ordering::SeqCst);
    assert_eq!(asked(&fixture, "GET", "/api/devices").await?.status(), 503);
    assert!(lock(&fixture.hub.reached).is_none());
    Ok(())
}

#[tokio::test]
async fn a_socket_the_hub_closes_says_the_hub_is_gone() -> anyhow::Result<()> {
    let fixture = fixture().await?;
    let (port, server) = front(&fixture).await?;
    let mut request =
        format!("ws://127.0.0.1:{port}/api/device-hub/api/devices/ws").into_client_request()?;
    let bearer = "Bearer read".parse()?;
    request.headers_mut().insert(header::AUTHORIZATION, bearer);
    let (mut client, _) = timeout(PATIENCE, tokio_tungstenite::connect_async(request)).await??;
    client.send(Message::text("bye")).await?;
    let end = timeout(PATIENCE, client.next()).await?;
    let Some(Ok(Message::Close(Some(frame)))) = end else {
        anyhow::bail!("{end:?}");
    };
    assert_eq!(u16::from(frame.code), 1011);
    server.abort();
    Ok(())
}
