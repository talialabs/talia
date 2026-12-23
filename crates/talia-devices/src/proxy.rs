//! The device hub behind the server (`DeviceHubProxy.ts`). A hub on loopback
//! runs commands and takes actions from whoever reaches it, so only named paths
//! pass it, with read scope for pictures and operate scope for input and
//! tuning. The client's credential stays here and the hub's token is added.

use std::sync::{Arc, LazyLock};
use std::time::Duration;

use axum::body::{Body, to_bytes};
use axum::extract::ws::{CloseFrame, Message as ClientMessage, WebSocket, WebSocketUpgrade};
use axum::extract::{FromRequestParts as _, Request};
use axum::http::header::{self, HeaderMap, HeaderName, HeaderValue};
use axum::http::{Method, StatusCode};
use axum::response::{IntoResponse as _, Response};
use futures_util::{Sink, SinkExt as _, StreamExt as _};
use regex::RegexSet;
use serde_json::{Value, json};
use talia_app::ClientSession;
use talia_auth::{Connection, SessionCheck, TicketUse};
use talia_prims::UuidSource;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio_rustls::TlsConnector;
use tokio_rustls::rustls::ClientConfig;
use tokio_rustls::rustls::pki_types::ServerName;
use tokio_tungstenite::tungstenite::Message as HubMessage;
use tokio_tungstenite::tungstenite::client::IntoClientRequest as _;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use tokio_tungstenite::{WebSocketStream, client_async_with_config};

use crate::http::Http;
use crate::service::{DeviceService, ReadyHost};
use crate::still_frame;

pub const ROUTE_PREFIX: &str = "/api/device-hub";
const OPEN_TIMEOUT: Duration = Duration::from_secs(10);
/// What the `ws` library takes by default.
const MAX_MESSAGE: usize = 100 * 1024 * 1024;
/// How long the hub may take to start an answer.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(300);
/// The socket close code of a hub that went away or would not talk.
const HUB_GONE: u16 = 1011;
/// serve-sim answers this with the hub's session token among its settings.
const SERVE_SIM_API: &str = "/vendor/serve-sim/api";
const MAX_API_BODY: usize = 4 * 1024 * 1024;

const READ_SCOPE: &str = "orchestration:read";
const OPERATE_SCOPE: &str = "orchestration:operate";

/// Paths that are read.
static ALLOWED: LazyLock<Option<RegexSet>> = LazyLock::new(|| {
    RegexSet::new([
        r"^/api/devices$",
        r"^/vendor/serve-sim/api$",
        r"^/vendor/serve-sim/api/screenshot$",
        r"^/vendor/serve-sim/api/event-log(/events)?$",
        r"^/vendor/serve-sim/helper/[^/]+/(stream\.mjpeg|stream\.avcc|config|health|ax|foreground)$",
        r"^/vendor/serve-sim/helper/[^/]+/panel/(1|3)/stream\.avcc$",
        r"^/vendor/serve-sim/helper/[^/]+/webrtc/(offer|close)$",
        r"^/vendor/serve-sim/appstate$",
        r"^/vendor/serve-emu/api$",
        r"^/vendor/serve-emu/api/(devices|screenshot|stream-mode|stream-settings|accessibility|fold)$",
        r"^/vendor/serve-emu/health$",
    ])
    .ok()
});

/// Paths that take methods besides GET; one missing from [`ALLOWED`] takes no
/// GET.
static MUTABLE: LazyLock<Option<RegexSet>> = LazyLock::new(|| {
    RegexSet::new([
        r"^/vendor/serve-sim/api/screenshot$",
        // WebRTC signalling opens and closes a view, so read scope.
        r"^/vendor/serve-sim/helper/[^/]+/webrtc/(offer|close)$",
        r"^/vendor/serve-emu/webrtc/(offer|close)$",
        r"^/vendor/serve-emu/api/(screenshot|stream-mode|stream-settings)$",
        r"^/vendor/serve-emu/api/fold$",
    ])
    .ok()
});

static SOCKETS: LazyLock<Option<RegexSet>> = LazyLock::new(|| {
    RegexSet::new([
        r"^/api/devices/ws$",
        r"^/vendor/serve-sim/helper/ws$",
        r"^/vendor/serve-emu/ws$",
    ])
    .ok()
});

static TUNING: LazyLock<Option<RegexSet>> =
    LazyLock::new(|| RegexSet::new([r"/api/(stream-(mode|settings)|fold)$"]).ok());

fn matches(set: &LazyLock<Option<RegexSet>>, path: &str) -> bool {
    set.as_ref().is_some_and(|set| set.is_match(path))
}

const DROPPED_REQUEST_HEADERS: [&str; 13] = [
    "host",
    "connection",
    "upgrade",
    "sec-websocket-key",
    "sec-websocket-version",
    "sec-websocket-extensions",
    "sec-websocket-protocol",
    "cookie",
    "authorization",
    "dpop",
    "content-length",
    "accept-encoding",
    // The client's HTTPS hop would make the hub reject our loopback origin.
    "x-forwarded-proto",
];

/// A cookie or `Clear-Site-Data` of an upstream would act on this origin; the
/// others describe the hop to the hub.
const DROPPED_RESPONSE_HEADERS: [&str; 5] = [
    "content-encoding",
    "transfer-encoding",
    "connection",
    "set-cookie",
    "clear-site-data",
];

fn text(status: StatusCode, body: &'static str) -> Response {
    (status, [(header::CONTENT_TYPE, "text/plain")], body).into_response()
}

fn failed() -> Response {
    StatusCode::INTERNAL_SERVER_ERROR.into_response()
}

/// The methods upstream's HTTP client knows.
fn known(method: &Method) -> bool {
    [
        Method::GET,
        Method::HEAD,
        Method::POST,
        Method::PUT,
        Method::DELETE,
        Method::PATCH,
        Method::OPTIONS,
        Method::TRACE,
    ]
    .contains(method)
}

/// The tokens a request to the hub carries, which no browser may be shown.
fn secrets(headers: &[(String, String)]) -> Vec<String> {
    headers
        .iter()
        .filter(|(name, _)| name.eq_ignore_ascii_case("authorization"))
        .map(|(_, value)| value.strip_prefix("Bearer ").unwrap_or(value).to_owned())
        .filter(|token| !token.is_empty())
        .collect()
}

fn holds(bytes: &[u8], secrets: &[String]) -> bool {
    secrets.iter().any(|secret| {
        bytes
            .windows(secret.len())
            .any(|window| window == secret.as_bytes())
    })
}

fn drop_exec_token(value: &mut Value) {
    match value {
        Value::Object(map) => {
            // Not `remove`, which would move the last key into its place.
            map.shift_remove("execToken");
            map.values_mut().for_each(drop_exec_token);
        }
        Value::Array(items) => items.iter_mut().for_each(drop_exec_token),
        _ => {}
    }
}

/// serve-sim's settings without the hub's token, which would let whoever reads
/// it run commands through the hub. `None` if it cannot be shown to be gone.
async fn without_token(head: &HeaderMap, body: Body, secrets: &[String]) -> Option<Vec<u8>> {
    // A packed body would hide the token from the look for it.
    let encoding = head.get(header::CONTENT_ENCODING);
    if encoding.is_some_and(|encoding| encoding != "identity") {
        return None;
    }
    let body = to_bytes(body, MAX_API_BODY).await.ok()?;
    let body = match serde_json::from_slice::<Value>(&body) {
        Ok(mut value) => {
            drop_exec_token(&mut value);
            talia_json::stringify(&value).into_bytes()
        }
        Err(_) => body.to_vec(),
    };
    (!holds(&body, secrets)).then_some(body)
}

pub struct HubProxy {
    pub devices: Arc<DeviceService>,
    pub auth: Arc<dyn SessionCheck>,
    /// Trace ids of refusals.
    pub uuids: Arc<dyn UuidSource>,
    pub http: Http,
}

struct Upstream {
    url: String,
    headers: Vec<(String, String)>,
    protocols: Vec<String>,
}

impl HubProxy {
    fn scope_required(&self, scope: &str) -> Response {
        let body = json!({
            "_tag": "EnvironmentScopeRequiredError",
            "code": "insufficient_scope",
            "requiredScope": scope,
            "requiredPermission": scope,
            "traceId": self.uuids.v4().replace('-', ""),
        });
        (
            StatusCode::FORBIDDEN,
            [(header::CONTENT_TYPE, "application/json")],
            body.to_string(),
        )
            .into_response()
    }

    /// Answers a request below [`ROUTE_PREFIX`].
    pub async fn handle(&self, request: Request) -> Response {
        let target = request
            .uri()
            .path_and_query()
            .map_or("/", |target| target.as_str());
        // Resolves dot segments, as upstream's `new URL` does, before any path
        // is compared.
        let Ok(url) = url::Url::parse(&format!("http://localhost{target}")) else {
            return text(StatusCode::BAD_REQUEST, "Bad Request");
        };
        let Some(rest) = url.path().strip_prefix(ROUTE_PREFIX) else {
            return text(StatusCode::NOT_FOUND, "Not Found");
        };
        let hub_path = if rest.is_empty() { "/" } else { rest };
        let upgrade = request
            .headers()
            .get(header::UPGRADE)
            .and_then(|value| value.to_str().ok())
            .is_some_and(|value| value.eq_ignore_ascii_case("websocket"));
        let allowed = if upgrade {
            matches(&SOCKETS, hub_path)
        } else {
            matches(&ALLOWED, hub_path) || matches(&MUTABLE, hub_path)
        };
        if !allowed {
            return text(StatusCode::NOT_FOUND, "Not Found");
        }
        let read_only = matches!(*request.method(), Method::GET | Method::HEAD);
        if !upgrade && !matches(if read_only { &ALLOWED } else { &MUTABLE }, hub_path) {
            return text(StatusCode::METHOD_NOT_ALLOWED, "Method Not Allowed");
        }
        let controls_device = (upgrade && hub_path != "/api/devices/ws")
            || (!read_only && matches(&TUNING, hub_path));
        let (parts, body) = request.into_parts();
        let session = match self
            .auth
            .authenticate_upgrade(&parts, TicketUse::Media)
            .await
        {
            Ok(session) => session,
            Err(refused) => return refused,
        };
        let scope = if controls_device {
            OPERATE_SCOPE
        } else {
            READ_SCOPE
        };
        if !session.has_scope(scope) {
            return self.scope_required(scope);
        }

        let query = |wanted: &str| {
            url.query_pairs()
                .find(|(name, _)| name == wanted)
                .map(|(_, value)| value.into_owned())
        };
        let host_id = query("hostId");
        let Some(ready) = self.devices.live_hub(host_id.as_deref()).await else {
            return text(StatusCode::SERVICE_UNAVAILABLE, "Device hub is not running");
        };
        // The ticket is used here and never reaches the hub.
        let pairs: Vec<(String, String)> = url
            .query_pairs()
            .filter(|(name, _)| name != "wsTicket" && name != "hostId")
            .map(|(name, value)| (name.into_owned(), value.into_owned()))
            .collect();
        let screenshot_of = pairs
            .iter()
            .find(|(name, _)| name == "device")
            .map(|(_, value)| value.as_str())
            .filter(|device| !device.is_empty());
        if let Some(device) = screenshot_of
            && matches!(
                hub_path,
                "/vendor/serve-sim/api/screenshot" | "/vendor/serve-emu/api/screenshot"
            )
        {
            return self.screenshot(&ready, device).await;
        }
        let Some(upstream) = self.upstream(&ready, hub_path, &pairs).await else {
            // A host that ends devices itself may still list a session on one it
            // no longer routes; listing again drops it for every client.
            if ready.ready.devices.ends_devices()
                && let Err(error) = self.devices.retry_host(&ready.host_id).await
            {
                tracing::debug!(%error, "could not refresh a device host");
            }
            return text(StatusCode::NOT_FOUND, "Not Found");
        };
        if upgrade {
            return self.socket(parts, session, upstream).await;
        }
        if !known(&parts.method) {
            return text(StatusCode::METHOD_NOT_ALLOWED, "Method Not Allowed");
        }
        let settings = hub_path == SERVE_SIM_API;
        self.forward(parts, body, &session, upstream, settings)
            .await
    }

    async fn screenshot(&self, ready: &ReadyHost, device: &str) -> Response {
        match self.devices.screenshot(Some(&ready.host_id), device).await {
            Ok((_, png)) => (
                [
                    (header::CONTENT_TYPE, "image/png"),
                    (header::CACHE_CONTROL, "no-store, no-transform"),
                ],
                png,
            )
                .into_response(),
            Err(error) => {
                tracing::warn!(%error, "no screenshot");
                failed()
            }
        }
    }

    async fn upstream(
        &self,
        ready: &ReadyHost,
        hub_path: &str,
        pairs: &[(String, String)],
    ) -> Option<Upstream> {
        if let Some(router) = &ready.ready.upstream {
            // Hosts with several upstreams route and authenticate themselves.
            let routed = router.upstream(hub_path, pairs).await?;
            return Some(Upstream {
                url: routed.url,
                headers: routed.headers,
                protocols: routed.protocols,
            });
        }
        let search = if pairs.is_empty() {
            String::new()
        } else {
            let encoded = url::form_urlencoded::Serializer::new(String::new())
                .extend_pairs(pairs)
                .finish();
            format!("?{encoded}")
        };
        let hub = &ready.ready.hub;
        Some(Upstream {
            url: format!("{}{hub_path}{search}", hub.origin),
            headers: hub
                .token
                .iter()
                .map(|token| ("authorization".to_owned(), format!("Bearer {token}")))
                .collect(),
            protocols: Vec::new(),
        })
    }

    async fn socket(
        &self,
        mut parts: axum::http::request::Parts,
        session: ClientSession,
        upstream: Upstream,
    ) -> Response {
        // Like the `ws` library, take the first protocol a client offers.
        let offered = parts
            .headers
            .get(header::SEC_WEBSOCKET_PROTOCOL)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.split(',').next())
            .map(|value| value.trim().to_owned());
        let mut client = match WebSocketUpgrade::from_request_parts(&mut parts, &()).await {
            Ok(client) => client
                .max_message_size(MAX_MESSAGE)
                .max_frame_size(MAX_MESSAGE),
            Err(refused) => return refused.into_response(),
        };
        if let Some(protocol) = offered {
            client = client.protocols([protocol]);
        }
        let connection = self.auth.watched(&session).await;
        let tls = self.http.clone();
        client.on_upgrade(move |client| async move {
            relay(client, upstream, connection, tls.tls()).await;
        })
    }

    async fn forward(
        &self,
        parts: axum::http::request::Parts,
        body: Body,
        session: &ClientSession,
        upstream: Upstream,
        settings: bool,
    ) -> Response {
        let Ok(url) = url::Url::parse(&upstream.url) else {
            return failed();
        };
        let mut headers = HeaderMap::new();
        for (name, value) in &parts.headers {
            if !DROPPED_REQUEST_HEADERS.contains(&name.as_str()) {
                headers.append(name.clone(), value.clone());
            }
        }
        // serve-emu refuses a change whose origin differs from the request's.
        if headers.contains_key(header::ORIGIN)
            && let Ok(origin) = HeaderValue::from_str(&url.origin().ascii_serialization())
        {
            headers.insert(header::ORIGIN, origin);
        }
        // Asked for by name, so that what is passed on needs no decoding.
        headers.insert(
            header::ACCEPT_ENCODING,
            HeaderValue::from_static("identity"),
        );
        for (name, value) in &upstream.headers {
            if let (Ok(name), Ok(value)) = (
                HeaderName::from_bytes(name.as_bytes()),
                HeaderValue::from_str(value),
            ) {
                headers.insert(name, value);
            }
        }
        let sends_body = !matches!(parts.method, Method::GET | Method::HEAD);
        if sends_body && !headers.contains_key(header::CONTENT_TYPE) {
            headers.insert(
                header::CONTENT_TYPE,
                HeaderValue::from_static("application/octet-stream"),
            );
        }
        let mut request = Request::new(if sends_body { body } else { Body::empty() });
        *request.method_mut() = parts.method;
        let Ok(uri) = url.as_str().parse() else {
            return failed();
        };
        *request.uri_mut() = uri;
        *request.headers_mut() = headers;
        // Held until the body is dropped: a session that ends takes it along.
        let connection = self.auth.watched(session).await;
        let answer = tokio::select! {
            () = connection.ended.cancelled() => return failed(),
            answer = tokio::time::timeout(ANSWER_TIMEOUT, self.http.forward(request)) => answer,
        };
        let response = match answer {
            Ok(Ok(response)) => response,
            Ok(Err(error)) => {
                tracing::warn!(%error, "the device hub did not answer");
                return failed();
            }
            Err(_) => {
                tracing::warn!("the device hub did not answer in time");
                return failed();
            }
        };
        let (mut head, body) = response.into_parts();
        let secrets = secrets(&upstream.headers);
        let mut body = Body::new(body);
        if settings {
            let read = tokio::select! {
                () = connection.ended.cancelled() => return failed(),
                read = tokio::time::timeout(
                    ANSWER_TIMEOUT,
                    without_token(&head.headers, body, &secrets),
                ) => read,
            };
            let Ok(Some(rest)) = read else {
                tracing::warn!("the device hub's settings cannot be passed on");
                return failed();
            };
            head.headers.remove(header::CONTENT_LENGTH);
            body = Body::from(rest);
        }
        for name in DROPPED_RESPONSE_HEADERS {
            head.headers.remove(name);
        }
        let telling: Vec<HeaderName> = head
            .headers
            .iter()
            .filter(|(_, value)| holds(value.as_bytes(), &secrets))
            .map(|(name, _)| name.clone())
            .collect();
        for name in telling {
            head.headers.remove(name);
        }
        head.headers.insert(
            header::CACHE_CONTROL,
            HeaderValue::from_static("no-store, no-transform"),
        );
        head.headers.insert(
            header::X_CONTENT_TYPE_OPTIONS,
            HeaderValue::from_static("nosniff"),
        );
        head.headers.insert(
            header::CONTENT_SECURITY_POLICY,
            HeaderValue::from_static("default-src 'none'; sandbox"),
        );
        head.headers
            .entry(header::CONTENT_TYPE)
            .or_insert(HeaderValue::from_static("application/octet-stream"));
        let pictures = head
            .headers
            .get(header::CONTENT_TYPE)
            .is_some_and(|value| value.as_bytes().starts_with(b"multipart/x-mixed-replace"));
        let data = body.into_data_stream();
        let ended = connection.ended.clone();
        let held = move |chunk| {
            let _open: &Connection = &connection;
            chunk
        };
        let body = if pictures {
            head.headers.remove(header::CONTENT_LENGTH);
            let frames = still_frame::repeat(data);
            Body::from_stream(frames.take_until(ended.cancelled_owned()).map(held))
        } else {
            Body::from_stream(data.take_until(ended.cancelled_owned()).map(held))
        };
        let mut response = Response::new(body);
        *response.status_mut() = head.status;
        *response.headers_mut() = head.headers;
        response
    }
}

/// A hub's socket, plain or over TLS.
trait Wire: AsyncRead + AsyncWrite + Unpin + Send {}

impl<T: AsyncRead + AsyncWrite + Unpin + Send> Wire for T {}

/// Opens the socket of `upstream`, over TLS for an `https` address.
async fn dial(
    upstream: Upstream,
    tls: Option<Arc<ClientConfig>>,
) -> Result<WebSocketStream<Box<dyn Wire>>, String> {
    let url = upstream.url.replacen("http", "ws", 1);
    let target = url::Url::parse(&url).map_err(|error| error.to_string())?;
    let mut request = url
        .into_client_request()
        .map_err(|error| error.to_string())?;
    for (name, value) in &upstream.headers {
        if let (Ok(name), Ok(value)) = (
            HeaderName::from_bytes(name.as_bytes()),
            HeaderValue::from_str(value),
        ) {
            request.headers_mut().insert(name, value);
        }
    }
    if !upstream.protocols.is_empty()
        && let Ok(value) = HeaderValue::from_str(&upstream.protocols.join(", "))
    {
        request
            .headers_mut()
            .insert(header::SEC_WEBSOCKET_PROTOCOL, value);
    }
    let host = match target.host().ok_or("the address names no host")? {
        url::Host::Domain(name) => name.to_owned(),
        url::Host::Ipv4(address) => address.to_string(),
        url::Host::Ipv6(address) => address.to_string(),
    };
    // Through the environment's proxy, as upstream's `WebSocket` goes.
    let address = upstream.url.parse().map_err(|_| "no usable address")?;
    let tcp = talia_net::dial(talia_tls::client_config_or_none(), address)
        .await
        .map_err(|error| error.to_string())?;
    let wire: Box<dyn Wire> = if target.scheme() == "wss" {
        let tls = tls.ok_or("no TLS for device hosts")?;
        let name = ServerName::try_from(host).map_err(|error| error.to_string())?;
        let secured = TlsConnector::from(tls).connect(name, tcp).await;
        Box::new(secured.map_err(|error| error.to_string())?)
    } else {
        Box::new(tcp)
    };
    let config = WebSocketConfig::default()
        .max_message_size(Some(MAX_MESSAGE))
        .max_frame_size(Some(MAX_MESSAGE));
    let (socket, _) = client_async_with_config(request, wire, Some(config))
        .await
        .map_err(|error| error.to_string())?;
    Ok(socket)
}

/// Tells the browser that it is the hub that is gone.
async fn hub_gone<S: Sink<ClientMessage> + Unpin>(client: &mut S) {
    let frame = CloseFrame {
        code: HUB_GONE,
        reason: Default::default(),
    };
    let _ = client.send(ClientMessage::Close(Some(frame))).await;
}

/// Passes messages both ways until a side closes or the session ends.
async fn relay(
    mut client: WebSocket,
    upstream: Upstream,
    connection: Connection,
    tls: Option<Arc<ClientConfig>>,
) {
    let connecting = dial(upstream, tls);
    let hub = tokio::select! {
        () = connection.ended.cancelled() => return,
        connected = tokio::time::timeout(OPEN_TIMEOUT, connecting) => match connected {
            Ok(Ok(hub)) => hub,
            Ok(Err(error)) => {
                tracing::warn!(%error, "the device hub refused a socket");
                return hub_gone(&mut client).await;
            }
            Err(_) => return hub_gone(&mut client).await,
        },
    };
    let (mut to_hub, mut from_hub) = hub.split();
    let (mut to_client, mut from_client) = client.split();
    let downwards = async {
        while let Some(Ok(message)) = from_hub.next().await {
            let message = match message {
                HubMessage::Text(text) => ClientMessage::Text(text.as_str().into()),
                HubMessage::Binary(data) => ClientMessage::Binary(data),
                HubMessage::Close(_) => break,
                _ => continue,
            };
            if to_client.send(message).await.is_err() {
                break;
            }
        }
        hub_gone(&mut to_client).await;
        let _ = to_client.close().await;
    };
    let upwards = async {
        while let Some(Ok(message)) = from_client.next().await {
            let message = match message {
                ClientMessage::Text(text) => HubMessage::Text(text.as_str().into()),
                ClientMessage::Binary(data) => HubMessage::Binary(data),
                ClientMessage::Close(_) => break,
                _ => continue,
            };
            if to_hub.send(message).await.is_err() {
                break;
            }
        }
        let _ = to_hub.close().await;
    };
    tokio::select! {
        () = connection.ended.cancelled() => {}
        () = downwards => {}
        () = upwards => {}
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::process::Command;
    use std::sync::Arc;

    use anyhow::Context as _;
    use base64::Engine as _;
    use futures_util::{SinkExt as _, StreamExt as _};
    use tokio::net::TcpListener;
    use tokio_rustls::TlsAcceptor;
    use tokio_rustls::rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
    use tokio_rustls::rustls::{ClientConfig, RootCertStore, ServerConfig, crypto};
    use tokio_tungstenite::tungstenite::Message;
    use tokio_tungstenite::tungstenite::handshake::server::{Request, Response};

    use super::{Upstream, dial};

    fn der(file: &Path) -> anyhow::Result<Vec<u8>> {
        let text = std::fs::read_to_string(file)?;
        let body: String = text.lines().filter(|line| !line.starts_with('-')).collect();
        Ok(base64::engine::general_purpose::STANDARD.decode(body)?)
    }

    /// A certificate for loopback, made for the test and trusted by nothing else.
    fn certificate(dir: &Path) -> anyhow::Result<(Vec<u8>, Vec<u8>)> {
        // No extensions of the machine's own: a Mac's LibreSSL would add a
        // second `basicConstraints`.
        let config = "[req]\ndistinguished_name = name\n[name]\n";
        std::fs::write(dir.join("req.cnf"), config)?;
        let made = Command::new("openssl")
            .args([
                "req",
                "-config",
                "req.cnf",
                "-x509",
                "-nodes",
                "-days",
                "2",
                "-subj",
                "/CN=localhost",
            ])
            .args(["-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:prime256v1"])
            .args(["-addext", "subjectAltName=IP:127.0.0.1"])
            .args(["-addext", "basicConstraints=critical,CA:FALSE"])
            .args(["-keyout", "key.pem", "-out", "cert.pem"])
            .current_dir(dir)
            .output()
            .context("openssl")?;
        anyhow::ensure!(made.status.success(), "openssl failed");
        Ok((der(&dir.join("cert.pem"))?, der(&dir.join("key.pem"))?))
    }

    /// Upstream's `ws` speaks TLS to an `https` gateway; so must the panel's
    /// input, with the token in its header.
    #[tokio::test]
    #[allow(deprecated, reason = "the provider http.rs uses")]
    async fn input_reaches_a_gateway_over_tls() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let (certificate, key) = certificate(dir.path())?;
        let certificate = CertificateDer::from(certificate);
        let provider = Arc::new(crypto::ring::default_provider());
        let server = ServerConfig::builder_with_provider(provider.clone())
            .with_safe_default_protocol_versions()?
            .with_no_client_auth()
            .with_single_cert(
                vec![certificate.clone()],
                PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key)),
            )?;
        let mut roots = RootCertStore::empty();
        roots.add(certificate)?;
        let client = ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()?
            .with_root_certificates(roots)
            .with_no_client_auth();

        let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
        let port = listener.local_addr()?.port();
        let gateway = tokio::spawn(async move {
            let (tcp, _) = listener.accept().await?;
            let secured = TlsAcceptor::from(Arc::new(server)).accept(tcp).await?;
            let mut asked = String::new();
            let note = |request: &Request, response: Response| {
                let token = request.headers().get("authorization");
                let token = token
                    .and_then(|value| value.to_str().ok())
                    .unwrap_or_default();
                asked = format!("{} {token}", request.uri());
                Ok(response)
            };
            let mut socket = tokio_tungstenite::accept_hdr_async(secured, note).await?;
            let said = socket.next().await.context("nothing came")??;
            socket.send(said).await?;
            anyhow::Ok(asked)
        });

        let upstream = Upstream {
            url: format!("https://127.0.0.1:{port}/v1/leases/lease-1/input"),
            headers: vec![("authorization".to_owned(), "Bearer agent-token".to_owned())],
            protocols: Vec::new(),
        };
        let mut socket = dial(upstream, Some(Arc::new(client)))
            .await
            .map_err(anyhow::Error::msg)?;
        socket.send(Message::text("tap")).await?;
        let echoed = socket.next().await.context("no answer")??;
        assert_eq!(echoed.to_text()?, "tap");
        assert_eq!(
            gateway.await??,
            "/v1/leases/lease-1/input Bearer agent-token"
        );
        Ok(())
    }
}
