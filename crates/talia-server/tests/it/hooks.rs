//! Webhooks over a real connection: what a sender is told at an address that
//! ends with a slash, and when it sends too much.

use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpStream;

use crate::client::Client;
use crate::server::{Home, PATIENCE, Server};

/// More than the connection's buffers hold, so that the sender is still writing
/// when it is answered.
const TOO_LARGE: usize = 8 * 1024 * 1024;
const TIMES: usize = 20;
const PIECE: usize = 64 * 1024;
const ENDLESS: usize = 256 * 1024 * 1024;

/// The path of the webhook of a task of this server.
async fn a_hook(home: &Home, server: &Server) -> String {
    let mut client = Client::connect(server).await;
    let project = json!({
        "type": "project.create", "commandId": "create-hooks", "projectId": "project-hooks",
        "title": "Hooks", "workspaceRoot": home.project(),
    });
    let id = client.request("projects.mutate", project).await;
    let exit = client.next(&id).await["exit"].take();
    assert_eq!(exit["_tag"], "Success", "{exit}");
    let task = json!({
        "title": "Hooked", "prompt": "Say what came.", "enabled": true,
        "schedule": { "type": "webhook" }, "projectId": "project-hooks",
        "workspaceStrategy": { "type": "root" },
        "modelSelection": { "instanceId": "claudeAgent", "model": "claude-haiku-4-5" },
        "runtimeMode": "full-access", "interactionMode": "default",
    });
    let id = client.request("scheduledTasks.upsert", task).await;
    let exit = client.next(&id).await["exit"].take();
    let path = exit["value"]["task"]["webhook"]["path"].as_str();
    path.unwrap_or_else(|| panic!("{exit}")).to_owned()
}

#[derive(Clone, Copy)]
enum Framing {
    Announced,
    Chunked,
}

async fn connected(server: &Server, path: &str, length: &str, connection: &str) -> TcpStream {
    let host = server.origin.strip_prefix("http://").expect("an origin");
    let mut socket = TcpStream::connect(host).await.expect("a connection");
    let head = format!(
        "POST {path} HTTP/1.1\r\nHost: {host}\r\nConnection: {connection}\r\n{length}\r\n\r\n"
    );
    socket.write_all(head.as_bytes()).await.expect("it reads");
    socket
}

/// The status and the body of the next answer.
async fn answer(socket: &mut TcpStream) -> (u16, Value) {
    let read = async {
        let mut answer = Vec::new();
        let mut piece = [0; 4096];
        loop {
            if let Some((head, body)) = std::str::from_utf8(&answer)
                .expect("text")
                .split_once("\r\n\r\n")
                && let Ok(body) = talia_json::parse(body)
            {
                let status = head.split(' ').nth(1).and_then(|it| it.parse().ok());
                return (status.expect("a status"), body);
            }
            let read = socket.read(&mut piece).await.expect("an answer");
            assert_ne!(read, 0, "closed: {answer:?}");
            answer.extend_from_slice(&piece[..read]);
        }
    };
    tokio::time::timeout(PATIENCE, read)
        .await
        .expect("an answer")
}

/// Writes `size` bytes of a body, all of it before anything is read, as a sender
/// does that pays no attention meanwhile.
async fn write_body(socket: &mut TcpStream, framing: Framing, size: usize) -> std::io::Result<()> {
    let piece = vec![b'a'; PIECE];
    for _ in 0..size / PIECE {
        if matches!(framing, Framing::Chunked) {
            socket
                .write_all(format!("{PIECE:x}\r\n").as_bytes())
                .await?;
        }
        socket.write_all(&piece).await?;
        if matches!(framing, Framing::Chunked) {
            socket.write_all(b"\r\n").await?;
        }
    }
    if matches!(framing, Framing::Chunked) {
        socket.write_all(b"0\r\n\r\n").await?;
    }
    socket.flush().await
}

#[tokio::test]
async fn an_address_may_end_with_a_slash() {
    let home = Home::new();
    let server = Server::start(&home).await;
    let path = a_hook(&home, &server).await;
    for path in [path.clone(), format!("{path}/"), format!("{path}/?from=a")] {
        let mut socket = connected(&server, &path, "Content-Length: 2", "close").await;
        socket.write_all(b"{}").await.expect("it reads");
        let (status, body) = answer(&mut socket).await;
        assert_eq!(status, 202, "{path}: {body}");
    }
    let mut socket = connected(
        &server,
        "/api/hooks/wf-none.none/wrong/",
        "Content-Length: 0",
        "close",
    )
    .await;
    let (status, body) = answer(&mut socket).await;
    assert_eq!(
        (status, body["error"].as_str()),
        (404, Some("hook_not_found"))
    );
    server.stop().await;
}

#[tokio::test]
async fn a_sender_of_too_much_is_told_so() {
    let home = Home::new();
    let server = Server::start(&home).await;
    let path = a_hook(&home, &server).await;
    let announced = format!("Content-Length: {TOO_LARGE}");
    let chunked = "Transfer-Encoding: chunked";
    for round in 0..TIMES {
        for (framing, length) in [
            (Framing::Announced, announced.as_str()),
            (Framing::Chunked, chunked),
        ] {
            let connection = if round % 2 == 0 {
                "close"
            } else {
                "keep-alive"
            };
            let mut socket = connected(&server, &path, length, connection).await;
            let written = write_body(&mut socket, framing, TOO_LARGE).await;
            written.unwrap_or_else(|error| panic!("round {round}, {length}: {error}"));
            let (status, body) = answer(&mut socket).await;
            assert_eq!(status, 413, "{body}");
        }
    }
    // It is told before the rest came, too.
    let mut socket = connected(&server, &path, &announced, "keep-alive").await;
    assert_eq!(answer(&mut socket).await.0, 413);
    server.stop().await;
}

/// A sender that stops is let go well before the time all of it may take.
#[tokio::test]
async fn a_sender_that_stops_is_let_go() {
    let home = Home::new();
    let server = Server::start(&home).await;
    let length = format!("Content-Length: {TOO_LARGE}");
    let mut socket = connected(&server, "/api/hooks/none/wrong", &length, "keep-alive").await;
    assert_eq!(answer(&mut socket).await.0, 413);
    let mut rest = Vec::new();
    let closed = socket.read_to_end(&mut rest);
    let closed = tokio::time::timeout(Duration::from_secs(10), closed).await;
    closed.expect("closed").expect("cleanly");
    server.stop().await;
}

/// What is read away of a body that was refused has an end.
#[tokio::test]
async fn a_sender_without_end_is_cut_off() {
    let home = Home::new();
    let server = Server::start(&home).await;
    let length = format!("Content-Length: {ENDLESS}");
    let mut socket = connected(&server, "/api/hooks/none/wrong", &length, "keep-alive").await;
    let written = write_body(&mut socket, Framing::Announced, ENDLESS);
    let written = tokio::time::timeout(PATIENCE, written).await;
    assert!(written.expect("an end").is_err());
    server.stop().await;
}
