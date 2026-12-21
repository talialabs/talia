//! The route, over a socket.

use std::sync::Arc;

use anyhow::{Context, Result};
use axum::Router;
use serde_json::Value;
use talia_app::App;
use talia_kernel::testing::FakeSink;

use crate::fixture::{Filled, Projects, SCOPES, projects, same, shell_fixture};

/// Serves the route and returns its address.
async fn serve(app: &App) -> Result<String> {
    let route = app.http.first().context("no route")?;
    let router = Router::new().route(&route.path, route.handler.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let address = listener.local_addr()?;
    tokio::spawn(async move { axum::serve(listener, router).await });
    Ok(format!("http://{address}{}", route.path))
}

async fn get(url: &str, protocol: &str, scopes: Option<&str>) -> Result<(u16, Value)> {
    let client = reqwest::Client::new();
    let mut request = client
        .get(url)
        .header("x-t3-orchestration-protocol", protocol);
    if let Some(scopes) = scopes {
        request = request.header(SCOPES, scopes);
    }
    let response = request.send().await?;
    let status = response.status().as_u16();
    let body = response.text().await?;
    let body = match body.is_empty() {
        true => Value::Null,
        false => serde_json::from_str(&body)?,
    };
    Ok((status, body))
}

#[tokio::test]
async fn the_shell_route() -> Result<()> {
    let fixture = shell_fixture()?;
    let filled = Filled::new(&fixture["tables"]).await?;
    let listed = Projects(projects(&fixture["projects"])?);
    let app = filled.app(&FakeSink::default(), Arc::new(listed))?;
    let url = serve(&app).await?;
    let read = Some("orchestration:read");

    let query = "?compactShell=1&compactIds=1&omitIdleSubagents=1&omitOlderSettled=1&resumeFrom=3";
    let (status, ours) = get(&format!("{url}{query}"), "2", read).await?;
    assert_eq!(status, 200, "{ours}");
    // The route trims by the server's clock, which is not the fixture's.
    let theirs = &fixture["http"][3]["expected"]["threads"][0];
    same(&ours["threads"][0], theirs, "a thread");
    assert_eq!(ours["compactShell"], true);

    let (status, plain) = get(&url, "2", read).await?;
    assert_eq!(status, 200, "{plain}");
    same(
        &plain["threads"],
        &fixture["http"][0]["expected"]["threads"],
        "threads",
    );

    let (status, _) = get(&url, "1", read).await?;
    assert_eq!(status, 400);

    let (status, body) = get(&url, "2", Some("terminal:operate")).await?;
    assert_eq!(status, 403);
    assert_eq!(body["_tag"], "EnvironmentScopeRequiredError");
    assert_eq!(body["requiredScope"], "orchestration:read");

    // The refusal of the session check is sent as it is.
    let (status, _) = get(&url, "2", None).await?;
    assert_eq!(status, 401);
    Ok(())
}
