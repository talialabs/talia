//! The two routes over a socket, against upstream's recorded answers
//! (`upstream/http.mjs`).

use std::net::SocketAddr;

use anyhow::{Context, Result};
use axum::Router;
use regex::Regex;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};

use crate::fixture::{SCOPES, Server};

/// Serves the feature's routes on a port of their own.
async fn serve(server: &Server) -> Result<SocketAddr> {
    let router = server.app.http.iter().fold(Router::new(), |router, route| {
        router.route(&route.path, route.handler.clone())
    });
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let address = listener.local_addr()?;
    tokio::spawn(async move { axum::serve(listener, router).await });
    Ok(address)
}

/// The request of a step, as the recorder sent it.
fn request(server: &Server, address: SocketAddr, step: &Value) -> Result<String> {
    let method = step["method"].as_str().context("no method")?;
    let path = step["path"].as_str().context("no path")?;
    let body = match (step["text"].as_str(), &step["body"]) {
        (Some(text), _) => Some(text.to_owned()),
        (None, Value::Null) => None,
        (None, body) => {
            let body = server.filled(body)?.to_string();
            let padding = Regex::new(r"\{x\*(\d+)\}")?.replace(&body, |found: &regex::Captures| {
                "x".repeat(found[1].parse().unwrap_or_default())
            });
            Some(padding.into_owned())
        }
    };
    let mut request =
        format!("{method} {path} HTTP/1.1\r\nhost: {address}\r\nconnection: close\r\n");
    let scopes = match step["who"].as_str() {
        Some("owner") => Some("orchestration:read orchestration:operate settings:write"),
        Some("operator") => Some("orchestration:read orchestration:operate"),
        Some("reader") => Some("orchestration:read"),
        _ => None,
    };
    if let Some(scopes) = scopes {
        request += &format!("{SCOPES}: {scopes}\r\n");
    }
    if let Some(body) = &body {
        let kind = step["type"].as_str().unwrap_or("application/json");
        request += &format!("content-type: {kind}\r\ncontent-length: {}\r\n", body.len());
    }
    request += "\r\n";
    request += body.as_deref().unwrap_or_default();
    Ok(request)
}

/// Status, content type, framing and body.
async fn send(address: SocketAddr, request: String) -> Result<Value> {
    let (mut reading, mut writing) = TcpStream::connect(address).await?.into_split();
    // A body that is refused unread may not go out whole.
    let sent = tokio::spawn(async move {
        let _ = writing.write_all(request.as_bytes()).await;
        writing
    });
    let mut answer = Vec::new();
    let _ = reading.read_to_end(&mut answer).await;
    drop(sent);
    let answer = String::from_utf8(answer)?;
    let (head, body) = answer.split_once("\r\n\r\n").context("no head")?;
    let status: u16 = head.split(' ').nth(1).context("no status")?.parse()?;
    let header = |name: &str| {
        head.lines().find_map(|line| {
            let (key, value) = line.split_once(": ")?;
            key.eq_ignore_ascii_case(name).then(|| value.to_owned())
        })
    };
    let chunked = header("transfer-encoding").as_deref() == Some("chunked");
    let body = match (chunked, body) {
        (true, "0\r\n\r\n") => json!(""),
        (false, body) => serde_json::from_str(body).unwrap_or_else(|_| json!(body)),
        (true, body) => anyhow::bail!("a chunked body: {body}"),
    };
    Ok(json!({
        "status": status,
        "contentType": header("content-type"),
        "framing": if chunked { "chunked" } else { "length" },
        "body": body,
    }))
}

/// Times and trace ids, as the recorder blanks them.
fn scrubbed(value: &Value) -> Result<Value> {
    let time = Regex::new(r#""\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(\.\d+)?Z""#)?;
    let trace = Regex::new(r#""traceId":"[^"]+""#)?;
    let text = value.to_string();
    let text = time.replace_all(&text, r#""<time>""#);
    let text = trace.replace_all(&text, r#""traceId":"<trace>""#);
    Ok(serde_json::from_str(&text)?)
}

#[tokio::test]
async fn the_routes_answer_as_upstreams_do() -> Result<()> {
    let steps: Vec<Value> = serde_json::from_str(include_str!("../fixtures/http.json"))?;
    let server = Server::new("a", false).await?;
    let address = serve(&server).await?;
    for step in &steps {
        let name = step["name"].as_str().unwrap_or_default();
        let request = request(&server, address, step)?;
        let ours = send(address, request).await.context(name.to_owned())?;
        let ours = scrubbed(&server.blanked(&ours)?)?;
        let theirs = &step["answer"];
        if step["who"] == "nobody" {
            // Who is nobody is for the session check to say, not these routes.
            assert_eq!(ours["status"], theirs["status"], "{name}");
            continue;
        }
        assert_eq!(&ours, theirs, "{name}");
    }
    Ok(())
}
