//! The route, over a socket.

use std::net::SocketAddr;
use std::sync::Arc;

use anyhow::{Context, Result};
use axum::Router;
use serde_json::{Value, json};
use talia_app::App;
use talia_kernel::testing::FakeSink;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};

use crate::fixture::{Filled, Projects, SCOPES, projects, restored, same, shell_fixture};

/// Serves the route on a port of its own.
async fn serve(app: &App) -> Result<(SocketAddr, String)> {
    let route = app.http.first().context("no route")?;
    let router = Router::new().route(&route.path, route.handler.clone());
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let address = listener.local_addr()?;
    tokio::spawn(async move { axum::serve(listener, router).await });
    Ok((address, route.path.clone()))
}

async fn get(
    address: SocketAddr,
    path: &str,
    protocol: &str,
    scopes: Option<&str>,
) -> Result<(u16, Value)> {
    let scopes = match scopes {
        Some(scopes) => format!("{SCOPES}: {scopes}\r\n"),
        None => String::new(),
    };
    let request = format!(
        "GET {path} HTTP/1.1\r\nhost: {address}\r\nconnection: close\r\n\
         x-t3-orchestration-protocol: {protocol}\r\n{scopes}\r\n"
    );
    let mut stream = TcpStream::connect(address).await?;
    stream.write_all(request.as_bytes()).await?;
    let mut answer = String::new();
    stream.read_to_string(&mut answer).await?;
    let (head, body) = answer.split_once("\r\n\r\n").context("no head")?;
    let status = head.split(' ').nth(1).context("no status")?.parse()?;
    // Upstream sends an empty refusal with no length.
    let chunked = head.to_lowercase().contains("transfer-encoding: chunked");
    let body = match body {
        "" => Value::Null,
        "0\r\n\r\n" if chunked => json!("empty, chunked"),
        body => serde_json::from_str(body)?,
    };
    Ok((status, body))
}

#[tokio::test]
async fn the_shell_route() -> Result<()> {
    let fixture = shell_fixture()?;
    let filled = Filled::new(&fixture["tables"]).await?;
    let listed = Projects(projects(&fixture["projects"])?);
    let app = filled.app(&FakeSink::default(), Arc::new(listed))?;
    let (server, path) = serve(&app).await?;
    let read = Some("orchestration:read");

    let query = "?compactShell=1&compactIds=1&omitIdleSubagents=1&omitOlderSettled=1";
    let (status, ours) = get(server, &format!("{path}{query}"), "2", read).await?;
    assert_eq!(status, 200, "{ours}");
    // The route trims by the server's clock, which is not the fixture's.
    let theirs = &fixture["http"][3]["expected"]["threads"][0];
    same(&ours["threads"][0], theirs, "a thread");
    assert_eq!(ours["compactShell"], true);

    // A client that holds rows keeps them, if the socket can send what it missed.
    for (after, resumes) in [
        ("3", true),
        ("108", true),
        ("109", false),
        ("-1", false),
        ("x", false),
    ] {
        let path = format!("{path}?resumeFrom={after}");
        let (status, body) = get(server, &path, "2", read).await?;
        assert_eq!(status, 200, "{body}");
        assert_eq!(body == json!({ "resumable": true }), resumes, "{after}");
        assert_eq!(body.get("threads").is_some(), !resumes, "{after}");
    }

    let (status, plain) = get(server, &path, "2", read).await?;
    assert_eq!(status, 200, "{plain}");
    same(
        &plain["threads"],
        &fixture["http"][0]["expected"]["threads"],
        "threads",
    );

    let (status, body) = get(server, &path, "1", read).await?;
    assert_eq!((status, body), (400, json!("empty, chunked")));

    let (status, body) = get(server, &path, "2", Some("terminal:operate")).await?;
    assert_eq!(status, 403);
    assert_eq!(body["_tag"], "EnvironmentScopeRequiredError");
    assert_eq!(body["requiredScope"], "orchestration:read");

    // The refusal of the session check is sent as it is.
    let (status, _) = get(server, &path, "2", None).await?;
    assert_eq!(status, 401);
    Ok(())
}

#[tokio::test]
async fn a_place_in_a_log_that_is_gone_is_not_resumable() -> Result<()> {
    let fixture = shell_fixture()?;
    let mut filled = Filled::new(&fixture["tables"]).await?;
    filled.runs = Some(restored(100));
    let listed = Projects(projects(&fixture["projects"])?);
    let app = filled.app(&FakeSink::default(), Arc::new(listed))?;
    let (server, path) = serve(&app).await?;
    let read = Some("orchestration:read");
    for (query, resumes) in [
        ("resumeFrom=108", true),
        ("resumeFrom=108&eventLogId=now", true),
        ("resumeFrom=100&eventLogId=kept", true),
        ("resumeFrom=101&eventLogId=kept", false),
        ("resumeFrom=3&eventLogId=lost", false),
    ] {
        let (status, body) = get(server, &format!("{path}?{query}"), "2", read).await?;
        assert_eq!(status, 200, "{body}");
        if resumes {
            assert_eq!(body, json!({ "resumable": true }), "{query}");
        } else {
            assert_eq!(body["eventLogId"], "now", "{query}");
            assert!(body["threads"].is_array(), "{query}");
        }
    }
    Ok(())
}
