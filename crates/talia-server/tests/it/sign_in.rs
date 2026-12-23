//! The way in with real sign-in, as the web app takes it: the printed code, a
//! cookie, a ticket for the socket, and the cookie again after a restart.

use std::process::Stdio;

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;
use tokio::process::Command;

use crate::client::Client;
use crate::server::{Home, PATIENCE, Server, command_on};

pub struct Answer {
    pub status: u16,
    pub head: String,
    pub body: Value,
}

pub async fn http(
    server: &Server,
    line: &str,
    cookie: Option<&str>,
    body: Option<&Value>,
) -> Answer {
    let cookie = cookie.map_or_else(String::new, |cookie| format!("Cookie: {cookie}\r\n"));
    http_with(server, line, &cookie, body).await
}

/// `headers` are whole lines, each with its end.
pub async fn http_with(server: &Server, line: &str, headers: &str, body: Option<&Value>) -> Answer {
    let host = server.origin.strip_prefix("http://").expect("an origin");
    let body = body.map_or_else(String::new, talia_json::stringify);
    let request = format!(
        "{line} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n{headers}\
         Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
    let mut socket = TcpStream::connect(host)
        .await
        .unwrap_or_else(|error| panic!("{line}: {error}\n{}", server.log.text()));
    socket
        .write_all(request.as_bytes())
        .await
        .expect("it reads");
    let mut answer = String::new();
    let read = socket.read_to_string(&mut answer);
    tokio::time::timeout(PATIENCE, read)
        .await
        .expect("an answer")
        .expect("text");
    let Some((head, body)) = answer.split_once("\r\n\r\n") else {
        panic!("{line}: {answer:?}\n{}", server.log.text());
    };
    let status = head
        .split(' ')
        .nth(1)
        .and_then(|status| status.parse().ok());
    Answer {
        status: status.expect("a status"),
        head: head.to_owned(),
        body: talia_json::parse(body).unwrap_or(Value::Null),
    }
}

/// Starts a server with real sign-in; also gives the code it prints.
pub async fn start(home: &Home, port: &str) -> (Server, String) {
    signed_in_by(command_on(home, port)).await
}

/// [`start`] with a command of the caller's.
pub async fn signed_in_by(mut command: Command) -> (Server, String) {
    command
        .env_remove("TALIA_TEST_SESSION")
        .stdout(Stdio::piped());
    let mut server = Server::spawn(command).await;
    let mut lines = BufReader::new(server.take_stdout()).lines();
    let token = async {
        while let Some(line) = lines.next_line().await.expect("text") {
            if let Some(token) = line.strip_prefix("Token: ") {
                return token.to_owned();
            }
        }
        panic!("the server prints no token");
    };
    let token = tokio::time::timeout(PATIENCE, token)
        .await
        .expect("a token");
    (server, token)
}

/// The cookie the printed code gives.
pub async fn pair(server: &Server, token: &str) -> String {
    let paired = http(
        server,
        "POST /api/auth/browser-session",
        None,
        Some(&json!({ "credential": token })),
    )
    .await;
    assert_eq!(paired.status, 200, "{}", paired.head);
    paired
        .head
        .lines()
        .find_map(|line| {
            let (name, value) = line.split_once(": ")?;
            let cookie = name.eq_ignore_ascii_case("set-cookie").then_some(value)?;
            Some(cookie.split(';').next()?.to_owned())
        })
        .expect("a cookie")
}

pub async fn ticket(server: &Server, cookie: &str) -> String {
    let ticket = http(
        server,
        "POST /api/auth/websocket-ticket",
        Some(cookie),
        Some(&json!({})),
    )
    .await;
    assert_eq!(ticket.status, 200, "{}", ticket.head);
    ticket.body["ticket"].as_str().expect("a ticket").to_owned()
}

/// What the config stream says about sign-in, over a socket with a ticket.
async fn auth_of_config(server: &Server, cookie: &str) -> Value {
    let ticket = ticket(server, cookie).await;
    let mut client = Client::connect_with_ticket(server, &ticket).await;
    let id = client.request("subscribeServerConfig", json!({})).await;
    client.next(&id).await["values"][0]["config"]["auth"].take()
}

#[tokio::test]
async fn the_printed_code_lets_one_browser_in_and_its_cookie_stays_good() {
    let home = Home::new();
    let (server, token) = start(&home, "0").await;
    let credential = json!({ "credential": token });

    let cookie = pair(&server, &token).await;
    let again = http(
        &server,
        "POST /api/auth/browser-session",
        None,
        Some(&credential),
    )
    .await;
    assert_eq!(again.status, 401, "the code works once");

    let session = http(&server, "GET /api/auth/session", Some(&cookie), None).await;
    assert_eq!(session.body["authenticated"], true);
    let auth = auth_of_config(&server, &cookie).await;
    assert_eq!(auth, session.body["auth"]);
    let (name, secret) = cookie.split_once('=').expect("a cookie");
    assert_eq!(auth["sessionCookieName"], name);

    let (_, port) = server.origin.rsplit_once(':').expect("a port");
    let port = port.to_owned();
    let log = server.log.clone();
    server.stop().await;
    assert!(!log.text().contains(&token), "the code is in the log");
    assert!(!log.text().contains(secret), "the session is in the log");

    // On the same port, which the cookie's name contains.
    let (server, _) = start(&home, &port).await;
    let session = http(&server, "GET /api/auth/session", Some(&cookie), None).await;
    assert_eq!(session.body["authenticated"], true, "after a restart");
    server.stop().await;
}

/// The socket's own address says whether the way here limits an upload, and
/// the config tells the client.
#[tokio::test]
async fn the_way_a_socket_came_decides_the_upload_it_is_told() {
    let home = Home::new();
    let (server, token) = start(&home, "0").await;
    let cookie = pair(&server, &token).await;
    let routes = [(None, 2_147_483_648_u64), (Some("203.0.113.9"), 52_428_800)];
    for (from, limit) in routes {
        let ticket = ticket(&server, &cookie).await;
        let mut client = match from {
            Some(from) => Client::connect_forwarded(&server, &ticket, from).await,
            None => Client::connect_with_ticket(&server, &ticket).await,
        };
        let id = client.request("subscribeServerConfig", json!({})).await;
        let mut first = client.next(&id).await;
        let files =
            first["values"][0]["config"]["environment"]["capabilities"]["fileAttachments"].take();
        assert_eq!(files, json!({ "maxUploadBytes": limit }), "{from:?}");
    }
    server.stop().await;
}
