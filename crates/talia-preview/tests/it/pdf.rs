//! PDF pages: what a held response is answered with, against upstream's own,
//! and a tab that goes to one.

use axum::Router;
use axum::http::StatusCode;
use axum::http::header::CONTENT_TYPE;
use axum::response::Html;
use axum::routing::get;
use serde_json::{Value, json};
use talia_preview::browser::pdf;

use crate::support::{Server, installed_browser};

#[test]
fn a_held_response_is_answered_as_upstream_answers_it() {
    let recorded: Value = serde_json::from_str(include_str!("../fixtures/pdf.json")).unwrap();
    assert_eq!(pdf::pattern(), recorded["pattern"]);
    let cases = recorded["cases"].as_array().unwrap();
    assert!(cases.len() > 30);
    for case in cases {
        let event = &case[0];
        let (method, params) = pdf::answer(event, "main");
        assert_eq!(json!([method, params]), case[1], "{event}");
    }
}

/// `/` is open; `/api/assets/t/` holds a PDF, a page named like one, and
/// nothing else.
async fn site() -> anyhow::Result<String> {
    let router = Router::new()
        .route(
            "/",
            get(|| async { Html("<!doctype html><title>open</title>") }),
        )
        .route(
            "/api/assets/t/My%20Report.pdf",
            get(|| async { ([(CONTENT_TYPE, "application/pdf")], "%PDF-1.4\n%%EOF\n") }),
        )
        .route(
            "/api/assets/t/page.pdf",
            get(|| async { Html("<!doctype html><title>a page</title>") }),
        )
        .fallback(|| async { StatusCode::NOT_FOUND });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let address = format!("http://{}", listener.local_addr()?);
    tokio::spawn(async move { axum::serve(listener, router).await });
    Ok(address)
}

#[tokio::test]
async fn a_tab_shows_a_stand_in_for_a_pdf_of_the_servers_assets() -> anyhow::Result<()> {
    let Some(browser) = installed_browser() else {
        eprintln!("skipped: no headless browser in Playwright's cache");
        return Ok(());
    };
    let site = site().await?;
    let server = Server::start(Some(&browser)).await?;
    let report = format!("{site}/api/assets/t/My%20Report.pdf");
    let tab = server.open_tab(&report).await?;
    let shown = |tab: &Value| {
        tab["navStatus"]["_tag"] == "Success" && tab["navStatus"]["title"] == "My Report.pdf"
    };
    // The headless shell would have downloaded the file instead.
    let status = server.until(shown).await?;
    assert_eq!(status["navStatus"]["url"], json!(report));
    assert_eq!(status["navStatus"]["download"], Value::Null);

    let mut viewer = server.watch(&tab, "operator").await?;
    viewer.send(json!({ "type": "takeControl" })).await?;
    viewer
        .send(json!({ "type": "navigate", "url": format!("{site}/") }))
        .await?;
    server
        .until(|tab| tab["navStatus"]["title"] == "open")
        .await?;
    viewer
        .send(json!({ "type": "history", "delta": -1 }))
        .await?;
    server.until(shown).await?;

    // What is no PDF after all fails to load.
    for name in ["gone.pdf", "page.pdf"] {
        let address = format!("{site}/api/assets/t/{name}");
        viewer
            .send(json!({ "type": "navigate", "url": address }))
            .await?;
        let failed = server
            .until(|tab| tab["navStatus"]["url"] == json!(address))
            .await?;
        let failed = server
            .until(|tab| tab["navStatus"]["_tag"] == "LoadFailed")
            .await
            .map_err(|error| error.context(format!("after {failed}")))?;
        assert_eq!(failed["navStatus"]["description"], "ERR_FAILED");
    }
    Ok(())
}
