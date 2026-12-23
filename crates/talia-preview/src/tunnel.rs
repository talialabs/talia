//! The preview tunnel (`preview/PreviewTunnel.ts`): a remote desktop's preview
//! reaches this machine's loopback ports through it, one TCP connection per
//! WebSocket, as raw bytes, so pages keep their own origin and sockets.
//!
//! This is a way into the machine, so all of it is here: it takes a session
//! with `terminal:operate`, goes to loopback only and never to this server, and
//! ends with the session, with the setting and with the server.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::sync::Arc;
use std::time::Duration;

use axum::extract::ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade};
use axum::extract::{FromRequestParts as _, Request};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use futures_util::stream::{SplitSink, SplitStream};
use futures_util::{SinkExt as _, StreamExt as _};
use serde_json::json;
use talia_auth::TicketUse;
use talia_prims::timeout;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpStream;

use crate::feature::Services;

pub(crate) const PATH: &str = "/api/preview/tunnel";
/// Marks a refusal about the port itself, so that a client can tell "nothing
/// listens there" from a proxy saying the environment is down.
const PORT_REFUSED: &str = "x-t3-tunnel-port-refused";
/// Marks a refusal because the tunnel is switched off.
const DISABLED: &str = "x-t3-tunnel-disabled";

const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
/// How long a closed tunnel waits for its client to have read what is left
/// and closed too.
const CLOSE_TIMEOUT: Duration = Duration::from_secs(5);
const CHUNK: usize = 64 * 1024;
/// The largest message of a client, as `ws` takes it upstream.
const MAX_MESSAGE: usize = 100 * 1024 * 1024;

fn text(status: StatusCode, mark: Option<&'static str>, body: String) -> Response {
    let kind = [(header::CONTENT_TYPE, "text/plain")];
    let mut response = (status, kind, body).into_response();
    if let Some(mark) = mark {
        let value = axum::http::HeaderValue::from_static("1");
        response.headers_mut().insert(mark, value);
    }
    response
}

/// The port the query names, as `Number` reads it.
fn port(query: &str) -> Option<u16> {
    let (_, value) =
        url::form_urlencoded::parse(query.as_bytes()).find(|(name, _)| name == "port")?;
    let value = talia_prims::js::trim(&value);
    // After a prefix there are only digits: Rust would take a `+` there.
    let based = |radix| {
        let digits = &value[2..];
        let plain = digits.bytes().all(|byte| byte.is_ascii_alphanumeric());
        let number = u32::from_str_radix(digits, radix).ok();
        number.filter(|_| plain).map(f64::from)
    };
    let number = match value.get(..2) {
        Some("0x" | "0X") => based(16),
        Some("0o" | "0O") => based(8),
        Some("0b" | "0B") => based(2),
        _ => value.parse::<f64>().ok(),
    }?;
    let whole = number.fract() == 0.0 && (1.0..=65_535.0).contains(&number);
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    whole.then_some(number as u16)
}

async fn dial(services: &Services, port: u16) -> Option<TcpStream> {
    let loopback = [
        IpAddr::from(Ipv4Addr::LOCALHOST),
        IpAddr::from(Ipv6Addr::LOCALHOST),
    ];
    for address in loopback {
        let connect = TcpStream::connect((address, port));
        if let Some(Ok(stream)) = timeout(&*services.clock, CONNECT_TIMEOUT, connect).await {
            return Some(stream);
        }
    }
    None
}

pub(crate) async fn serve(services: &Services, request: Request) -> Response {
    let (mut parts, _) = request.into_parts();
    let upgrading = parts
        .headers
        .get(header::UPGRADE)
        .is_some_and(|value| value.as_bytes().eq_ignore_ascii_case(b"websocket"));
    let port = port(parts.uri.query().unwrap_or_default());
    let Some(port) = port.filter(|_| upgrading) else {
        return text(StatusCode::BAD_REQUEST, None, "Bad Request".to_owned());
    };
    let session = match services
        .auth
        .authenticate_upgrade(&parts, TicketUse::Media)
        .await
    {
        Ok(session) => session,
        Err(refusal) => return refusal,
    };
    if !session.has_scope("terminal:operate") {
        let body = json!({
            "_tag": "EnvironmentScopeRequiredError",
            "code": "insufficient_scope",
            "requiredScope": "terminal:operate",
            "requiredPermission": "terminal:operate",
            "traceId": services.uuids.v4().replace('-', ""),
        });
        let kind = [(header::CONTENT_TYPE, "application/json")];
        let body = talia_json::stringify(&body);
        return (StatusCode::FORBIDDEN, kind, body).into_response();
    }
    // Heard from before the setting is read: a switch-off meanwhile counts.
    // No managed policy is read by talia.
    let changes = services.settings.values();
    if !services.settings.current().enable_preview_tunnel {
        let said = "The preview tunnel is turned off on this T3 Code server.";
        return text(StatusCode::FORBIDDEN, Some(DISABLED), said.to_owned());
    }
    // A way to this server would hand a page a client of its own machine,
    // which is trusted further.
    if port == services.port {
        let said = format!("Port {port} is this T3 Code server's own port.");
        return text(StatusCode::FORBIDDEN, Some(PORT_REFUSED), said);
    }
    // Before the upgrade, so that a dead port fails the handshake.
    let Some(stream) = dial(services, port).await else {
        let said = format!("Nothing accepted a connection on loopback port {port}.");
        return text(StatusCode::NOT_FOUND, Some(PORT_REFUSED), said);
    };
    let watched = services.auth.watched(&session).await;
    let upgrade = match WebSocketUpgrade::from_request_parts(&mut parts, &()).await {
        Ok(upgrade) => upgrade,
        Err(refusal) => return refusal.into_response(),
    };
    let stopping = services.stopping.clone();
    let clock = Arc::clone(&services.clock);
    let upgrade = upgrade
        .max_message_size(MAX_MESSAGE)
        .max_frame_size(MAX_MESSAGE);
    upgrade.on_upgrade(move |socket| async move {
        let over = async {
            let mut changes = changes;
            let switched_off = async {
                // Each change's own value: on again at once does not undo off.
                while let Some(changed) = changes.next().await {
                    if !changed.enable_preview_tunnel {
                        return;
                    }
                }
                // Changes that end without a switch-off never bring one.
                std::future::pending::<()>().await;
            };
            tokio::select! {
                () = switched_off => {}
                () = watched.ended.cancelled() => {}
                () = stopping.cancelled() => {}
            }
        };
        let (mut to_client, mut from_client) = carry(socket, stream, over).await;
        let close = Message::Close(Some(CloseFrame {
            code: 1000,
            reason: "".into(),
        }));
        // Read on until the client has closed too: a socket dropped with its
        // bytes unread is reset, and what was still under way to it is lost.
        let goodbye = async {
            let _ = to_client.send(close).await;
            while let Some(Ok(_)) = from_client.next().await {}
        };
        let _ = timeout(&*clock, CLOSE_TIMEOUT, goodbye).await;
    })
}

/// Passes bytes both ways until either side ends or `over`, each waiting for
/// the other to take them.
async fn carry(
    socket: WebSocket,
    stream: TcpStream,
    over: impl Future<Output = ()>,
) -> (SplitSink<WebSocket, Message>, SplitStream<WebSocket>) {
    let (mut from_port, mut to_port) = stream.into_split();
    let (mut to_client, mut from_client) = socket.split();
    {
        let down = async {
            let mut piece = vec![0; CHUNK];
            while let Ok(read @ 1..) = from_port.read(&mut piece).await {
                let message = Message::Binary(piece[..read].to_vec().into());
                if to_client.send(message).await.is_err() {
                    break;
                }
            }
        };
        let up = async {
            // A port that takes no more may still have an answer to be read:
            // what else the client sends is dropped, and the answer's end
            // ends the tunnel.
            let mut deaf = false;
            while let Some(Ok(message)) = from_client.next().await {
                let bytes = match message {
                    Message::Binary(bytes) => bytes,
                    Message::Text(said) => said.into(),
                    Message::Close(_) => break,
                    Message::Ping(_) | Message::Pong(_) => continue,
                };
                deaf = deaf || to_port.write_all(&bytes).await.is_err();
            }
        };
        tokio::select! {
            () = down => {}
            () = up => {}
            () = over => {}
        }
    }
    (to_client, from_client)
}
