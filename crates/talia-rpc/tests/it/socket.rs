//! The route and the WebSocket under it, against what upstream's answered to
//! the same bytes (`handshake.json`), and against an independent client.

use std::sync::Arc;
use std::time::Duration;

use axum::response::Response;
use axum::routing::get;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use flate2::{Decompress, FlushDecompress};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use talia_prims::SystemClock;
use talia_rpc::{ConnectionContext, RpcUpgrade, close_code};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio_tungstenite::tungstenite::{Message, protocol::frame::coding::CloseCode};

use crate::replay::{fixture, list, text};
use crate::toy;

const HANDSHAKE: &str = include_str!("../fixtures/handshake.json");

/// The key of RFC 6455's example.
const KEY: &str = "dGhlIHNhbXBsZSBub25jZQ==";

const PATH: &str = "/ws?orchestrationProtocol=2";

/// How long without a byte counts as the server having finished. Only the
/// case where nothing more is due waits this long.
const QUIET: Duration = Duration::from_millis(200);

/// Serves the toy methods on `/ws`, as `talia-server` would.
async fn serve(max_message_bytes: Option<usize>) -> std::net::SocketAddr {
    let router = Arc::new(toy::router());
    let clock = Arc::new(SystemClock::new());
    let route = get(move |upgrade: RpcUpgrade| async move {
        let desktop = upgrade.query().contains("subject=desktop-bootstrap");
        let response: Response =
            upgrade
                .compression(!desktop)
                .on_upgrade(move |mut socket| async move {
                    if let Some(max) = max_message_bytes {
                        socket.options_mut().max_message_bytes = max;
                    }
                    let revoke = toy::Revoke::default();
                    let context = ConnectionContext::new().with(revoke.clone());
                    let close = async move {
                        revoke.0.notified().await;
                        close_code::NORMAL
                    };
                    socket.serve(router, context, clock, close).await;
                });
        response
    });
    let app = axum::Router::new().route("/ws", route);
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("a port");
    let address = listener.local_addr().expect("an address");
    tokio::spawn(async move { axum::serve(listener, app).await });
    address
}

/// A client below the message level.
struct Raw {
    stream: TcpStream,
    buffer: Vec<u8>,
    ended: bool,
}

struct Answer {
    status: u16,
    /// Lowercase names.
    headers: Vec<(String, String)>,
}

impl Answer {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    }
}

impl Raw {
    async fn request(
        address: std::net::SocketAddr,
        path: &str,
        headers: &[(String, String)],
    ) -> (Self, Answer) {
        let mut stream = TcpStream::connect(address).await.expect("a connection");
        let mut request = format!("GET {path} HTTP/1.1\r\nHost: {address}\r\n");
        for (name, value) in headers {
            request.push_str(&format!("{name}: {value}\r\n"));
        }
        request.push_str("\r\n");
        stream.write_all(request.as_bytes()).await.expect("sent");
        let mut raw = Self {
            stream,
            buffer: Vec::new(),
            ended: false,
        };
        let end = loop {
            if let Some(end) = raw.buffer.windows(4).position(|four| four == b"\r\n\r\n") {
                break end;
            }
            assert!(raw.read().await, "no response to {path}");
        };
        let head = String::from_utf8_lossy(&raw.buffer[..end]).into_owned();
        raw.buffer.drain(..end + 4);
        let mut lines = head.split("\r\n");
        let status = lines
            .next()
            .and_then(|line| line.split(' ').nth(1))
            .and_then(|status| status.parse().ok())
            .expect("a status");
        let headers = lines
            .filter_map(|line| line.split_once(':'))
            .map(|(name, value)| (name.to_ascii_lowercase(), value.trim().to_owned()))
            .collect();
        (raw, Answer { status, headers })
    }

    /// Takes in what has come. False at the end or after [`QUIET`].
    async fn read(&mut self) -> bool {
        let mut chunk = [0; 65536];
        match tokio::time::timeout(QUIET, self.stream.read(&mut chunk)).await {
            Ok(Ok(read @ 1..)) => {
                self.buffer.extend_from_slice(&chunk[..read]);
                true
            }
            Ok(_) => {
                self.ended = true;
                false
            }
            Err(_) => false,
        }
    }

    /// The server's frames, once it has gone quiet: first byte and payload.
    async fn frames(&mut self) -> Vec<(u8, Vec<u8>)> {
        while self.read().await {}
        frames(&mut self.buffer)
    }
}

/// Takes the complete unmasked frames off the front of `buffer`.
fn frames(buffer: &mut Vec<u8>) -> Vec<(u8, Vec<u8>)> {
    let mut out = Vec::new();
    loop {
        let (length, start) = match buffer.get(1).map(|byte| byte & 0x7f) {
            Some(126) if buffer.len() >= 4 => {
                (usize::from(u16::from_be_bytes([buffer[2], buffer[3]])), 4)
            }
            Some(127) if buffer.len() >= 10 => {
                let length = buffer[2..10].try_into().expect("eight bytes");
                let length = u64::from_be_bytes(length);
                (usize::try_from(length).expect("a small frame"), 10)
            }
            Some(length @ ..126) => (usize::from(length), 2),
            _ => return out,
        };
        if buffer.len() < start + length {
            return out;
        }
        out.push((buffer[0], buffer[start..start + length].to_vec()));
        buffer.drain(..start + length);
    }
}

fn upgrade_headers(extra: &[(&str, &str)]) -> Vec<(String, String)> {
    [
        ("Connection", "Upgrade"),
        ("Upgrade", "websocket"),
        ("Sec-WebSocket-Version", "13"),
        ("Sec-WebSocket-Key", KEY),
    ]
    .iter()
    .chain(extra)
    .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
    .collect()
}

/// A masked frame holding `payload`. The mask is zero, which changes nothing.
fn masked(first: u8, payload: &[u8]) -> Vec<u8> {
    let mut out = vec![first];
    match u16::try_from(payload.len()) {
        Ok(length @ ..126) => out.push(0x80 | length.to_be_bytes()[1]),
        Ok(length) => {
            out.push(0x80 | 126);
            out.extend_from_slice(&length.to_be_bytes());
        }
        Err(_) => {
            out.push(0x80 | 127);
            out.extend_from_slice(&(payload.len() as u64).to_be_bytes());
        }
    }
    out.extend_from_slice(&[0; 4]);
    out.extend_from_slice(payload);
    out
}

fn echo(id: u32, value: &str) -> String {
    json!({ "_tag": "Request", "id": id, "tag": "test.echo", "payload": { "value": value }, "headers": [] })
        .to_string()
}

#[tokio::test]
async fn requests_that_are_not_upgrades_are_answered_as_upstreams() {
    let address = serve(None).await;
    let fixtures = fixture(HANDSHAKE);
    for case in list(&fixtures, "upgrade") {
        let path = text(case, "path");
        let headers: Vec<(String, String)> = case["headers"]
            .as_object()
            .into_iter()
            .flatten()
            .map(|(name, value)| (name.clone(), value.as_str().unwrap_or_default().to_owned()))
            .collect();
        let (mut raw, answer) = Raw::request(address, path, &headers).await;
        assert_eq!(json!(answer.status), case["status"], "{path}");
        assert_eq!(
            json!(answer.header("content-type")),
            case["contentType"],
            "{path}"
        );
        let length: usize = answer
            .header("content-length")
            .and_then(|length| length.parse().ok())
            .unwrap_or(0);
        while raw.buffer.len() < length && raw.read().await {}
        assert_eq!(
            String::from_utf8_lossy(&raw.buffer),
            text(case, "body"),
            "{path}"
        );
    }
}

#[tokio::test]
async fn refused_handshakes_are_upstreams() {
    let address = serve(None).await;
    let fixtures = fixture(HANDSHAKE);
    for case in list(&fixtures, "refused") {
        let headers: Vec<(String, String)> = case["headers"]
            .as_object()
            .into_iter()
            .flatten()
            .map(|(name, value)| (name.clone(), value.as_str().unwrap_or_default().to_owned()))
            .collect();
        let (_, answer) = Raw::request(address, PATH, &headers).await;
        assert_eq!(json!(answer.status), case["status"], "{case}");
    }
}

#[tokio::test]
async fn compression_is_negotiated_as_upstream_negotiates_it() {
    let address = serve(None).await;
    let fixtures = fixture(HANDSHAKE);
    for case in list(&fixtures, "extensions") {
        let offer = case["offer"].as_str();
        let headers = match offer {
            Some(offer) => upgrade_headers(&[("Sec-WebSocket-Extensions", offer)]),
            None => upgrade_headers(&[]),
        };
        let path = format!("{PATH}&subject={}", text(case, "subject"));
        let (mut raw, answer) = Raw::request(address, &path, &headers).await;
        assert_eq!(json!(answer.status), case["status"], "{offer:?}");
        assert_eq!(
            json!(answer.header("sec-websocket-extensions")),
            case["accepted"],
            "{offer:?}"
        );
        if answer.status != 101 {
            continue;
        }
        assert_eq!(
            json!(answer.header("sec-websocket-accept")),
            case["accept"],
            "{offer:?}"
        );
        // A small and a large reply.
        for (id, value) in [(0, "s".to_owned()), (1, "x".repeat(2000))] {
            let request = masked(0x81, echo(id, &value).as_bytes());
            raw.stream.write_all(&request).await.expect("sent");
        }
        let compressed: Vec<bool> = raw
            .frames()
            .await
            .iter()
            .map(|(first, _)| first & 0x40 != 0)
            .collect();
        assert_eq!(json!(compressed), case["compressed"], "{offer:?}");
    }
}

#[tokio::test]
async fn frames_are_taken_as_upstream_takes_them() {
    let address = serve(None).await;
    let fixtures = fixture(HANDSHAKE);
    let cases = list(&fixtures, "framing");
    assert!(cases.len() > 20);
    for case in cases {
        let label = text(case, "label");
        let (mut raw, answer) = Raw::request(address, PATH, &upgrade_headers(&[])).await;
        assert_eq!(answer.status, 101, "{label}");
        for piece in list(case, "send") {
            let bytes = STANDARD
                .decode(piece.as_str().unwrap_or_default())
                .expect("base64");
            // The server may be gone before the rest is written.
            let _ = raw.stream.write_all(&bytes).await;
        }
        let received: Vec<Value> = raw
            .frames()
            .await
            .iter()
            .map(|(first, payload)| json!([first, STANDARD.encode(payload)]))
            .collect();
        assert_eq!(json!(received), case["receive"], "{label}");
        assert_eq!(json!(raw.ended), case["ended"], "{label}");
    }
}

/// Undoes `permessage-deflate` as a client with context takeover does, which
/// reads a server without it too.
fn inflate(inflater: &mut Decompress, payload: &[u8]) -> Vec<u8> {
    let mut input = payload.to_vec();
    input.extend_from_slice(&[0, 0, 0xff, 0xff]);
    let mut out = Vec::with_capacity(1 << 20);
    let before = inflater.total_in();
    inflater
        .decompress_vec(&input, &mut out, FlushDecompress::Sync)
        .expect("deflate data");
    assert_eq!(inflater.total_in() - before, input.len() as u64);
    out
}

#[tokio::test]
async fn a_compressing_clients_bytes_get_upstreams_answers() {
    let address = serve(None).await;
    let fixtures = fixture(HANDSHAKE);
    let cases = list(&fixtures, "deflate");
    assert_eq!(cases.len(), 2);
    for case in cases {
        let offer = text(case, "offerHeader");
        let headers = upgrade_headers(&[("Sec-WebSocket-Extensions", offer)]);
        let path = format!("{PATH}&frameParts=1");
        let (mut raw, answer) = Raw::request(address, &path, &headers).await;
        assert_eq!(
            json!(answer.header("sec-websocket-extensions")),
            case["acceptedHeader"],
            "{offer}"
        );
        // Everything the `ws` client wrote, compressed messages and close.
        let bytes = STANDARD.decode(text(case, "clientBytes")).expect("base64");
        raw.stream.write_all(&bytes).await.expect("sent");
        let frames = raw.frames().await;
        let (close, data) = frames.split_last().expect("frames");
        assert_eq!(close.0, 0x88, "{offer}");

        let mut inflater = Decompress::new(false);
        let mut messages = Vec::new();
        let mut compressed = Vec::new();
        for (first, payload) in data {
            compressed.push(first & 0x40 != 0);
            let payload = if first & 0x40 != 0 {
                inflate(&mut inflater, payload)
            } else {
                payload.clone()
            };
            messages.push(String::from_utf8(payload).expect("text"));
        }
        assert_eq!(json!(compressed), case["serverCompressed"], "{offer}");
        assert_eq!(json!(messages), case["received"], "{offer}");
    }
}

#[tokio::test]
async fn an_independent_client_can_talk_and_be_closed() {
    let address = serve(None).await;
    let url = format!("ws://{address}{PATH}");
    let (mut socket, _) = tokio_tungstenite::connect_async(url).await.expect("open");

    socket
        .send(Message::text(echo(0, "hi")))
        .await
        .expect("sent");
    let reply = socket.next().await.expect("a reply").expect("a message");
    assert_eq!(
        reply.into_text().expect("text").as_str(),
        r#"{"_tag":"Exit","requestId":0,"exit":{"_tag":"Success","value":{"payload":"hi","headers":{}}}}"#
    );

    // The session is revoked: 1000, and the request before it gets nothing.
    for (id, method) in [(1, "test.never"), (2, "test.revoke")] {
        let request =
            json!({ "_tag": "Request", "id": id, "tag": method, "payload": null, "headers": [] });
        socket
            .send(Message::text(request.to_string()))
            .await
            .expect("sent");
    }
    let reply = socket.next().await.expect("a reply").expect("a message");
    assert!(
        reply
            .into_text()
            .expect("text")
            .contains(r#""requestId":2"#)
    );
    let close = socket.next().await.expect("a close").expect("a message");
    let Message::Close(Some(close)) = close else {
        panic!("expected a close frame, got {close:?}");
    };
    assert_eq!(close.code, CloseCode::Normal);
    // Answering it ends the connection.
    assert!(socket.next().await.is_none());
}

#[tokio::test]
async fn a_message_over_the_limit_closes_the_socket() {
    let address = serve(Some(1000)).await;
    for (frames_sent, over) in [
        (vec![masked(0x81, &[b' '; 1000])], false),
        (vec![masked(0x81, &[b' '; 1001])], true),
        // The fragments of a message count together.
        (
            vec![masked(0x01, &[b' '; 600]), masked(0x80, &[b' '; 600])],
            true,
        ),
    ] {
        let (mut raw, _) = Raw::request(address, PATH, &upgrade_headers(&[])).await;
        for frame in &frames_sent {
            let _ = raw.stream.write_all(frame).await;
        }
        let received = raw.frames().await;
        let closed = received
            .iter()
            .any(|(first, payload)| *first == 0x88 && payload == &1009_u16.to_be_bytes());
        assert_eq!(closed, over, "{received:?}");
    }
}
