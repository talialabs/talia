//! A recording of a tab, made by the browser's own encoder.

use axum::Router;
use axum::response::Html;
use axum::routing::get;
use serde_json::{Value, json};
use talia_preview::tools::broker::{Failure, Operation};

use crate::agent::World;
use crate::support::installed_browser;

/// A page that moves, so that there is something to see.
const PAGE: &str = "<!doctype html><title>moving</title>\
<style>@keyframes go { from { margin-left: 0 } to { margin-left: 400px } } \
div { width: 40px; height: 40px; background: #06c; animation: go 1s infinite alternate linear }\
</style><button onclick=\"this.textContent = 'pressed'\">press</button><div></div>";

fn told(failure: Failure) -> anyhow::Error {
    anyhow::anyhow!("{}: {}", failure.tag, failure.message)
}

#[tokio::test]
async fn an_agent_records_a_tab_and_gets_the_video() -> anyhow::Result<()> {
    let Some(browser) = installed_browser() else {
        eprintln!("no headless shell of Playwright's: skipped");
        return Ok(());
    };
    let world = World::start(&browser).await?;
    let agents = &world.agents;
    let app = Router::new().route("/", get(|| async { Html(PAGE) }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let address = format!("http://{}/", listener.local_addr()?);
    tokio::spawn(async move { axum::serve(listener, app).await });
    let call = |operation, input: Value| agents.call("one", operation, input, None);
    call(Operation::Open, json!({ "url": address, "show": false }))
        .await
        .map_err(told)?;

    let none = call(Operation::RecordingStop, json!({})).await;
    assert!(none.is_err(), "{none:?}");

    let started = call(Operation::RecordingStart, json!({}))
        .await
        .map_err(told)?;
    assert_eq!(started["recording"], true);
    // Started once: asked again, it says when.
    let again = call(Operation::RecordingStart, json!({}))
        .await
        .map_err(told)?;
    assert_eq!(again, started);
    call(Operation::Click, json!({ "locator": "button" }))
        .await
        .map_err(told)?;
    let saved = call(
        Operation::RecordingStop,
        json!({ "transferToEnvironment": true }),
    )
    .await
    .map_err(told)?;
    let kind = saved["mimeType"].as_str().unwrap_or_default();
    assert!(kind == "video/webm" || kind == "video/mp4", "{saved}");
    let path = std::path::PathBuf::from(saved["path"].as_str().unwrap_or_default());
    assert!(
        path.starts_with(world.home.path().join("userdata/attachments")),
        "{saved}"
    );
    let video = std::fs::read(&path)?;
    assert_eq!(Some(video.len() as u64), saved["sizeBytes"].as_u64());
    assert!(video.len() > 2_000, "{}", video.len());
    assert!(
        video.starts_with(&[0x1a, 0x45, 0xdf, 0xa3]) || video[4..8] == *b"ftyp",
        "{:?}",
        &video[..8]
    );
    let done = call(Operation::RecordingStop, json!({})).await;
    assert!(done.is_err(), "{done:?}");

    // A recording of a tab that closes goes with it.
    call(Operation::RecordingStart, json!({}))
        .await
        .map_err(told)?;
    call(Operation::Close, json!({})).await.map_err(told)?;
    world.server.shutdown().await;
    Ok(())
}
