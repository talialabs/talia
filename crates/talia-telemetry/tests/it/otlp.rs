//! `server.checkOtlpEndpoint`, against what upstream's own check answered and
//! sent (`tests/oracle/otlp.mjs`).

use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context as _, Result};
use serde_json::{Value, json};
use talia_telemetry::Machine;

use super::Server;
use super::web::Web;

fn answers(path: &str) -> Option<(u16, String)> {
    let status = match path.split('?').next().unwrap_or_default() {
        "/silent" => return None,
        "/none" => 204,
        "/moved" => 301,
        "/missing" => 404,
        "/broken" => 500,
        _ => 200,
    };
    Some((status, "{}".to_owned()))
}

/// The requests, without the headers only the model APIs are asked about.
fn seen(web: &Web) -> Vec<Value> {
    let mut received = web.received();
    for request in &mut received {
        if let Some(request) = request.as_object_mut() {
            request.remove("key");
            request.remove("version");
        }
    }
    received
}

#[tokio::test]
async fn an_endpoint_is_checked_as_upstream_checks_it() -> Result<()> {
    let cases: Vec<Value> = serde_json::from_str(include_str!("../fixtures/otlp.json"))?;
    let web = Web::start(Arc::new(answers)).await?;
    let spare = std::net::TcpListener::bind("127.0.0.1:0")?;
    let closed = spare.local_addr()?.port();
    drop(spare);
    let fill = |text: &str| {
        text.replace("{port}", &web.port.to_string())
            .replace("{closed}", &closed.to_string())
    };
    for case in cases {
        let saved = |name: &str| fill(case["saved"][name].as_str().unwrap_or_default());
        let observability = json!({
            "otlpTracesUrl": saved("traces"),
            "otlpMetricsUrl": saved("metrics"),
            "otlpLogsUrl": saved("logs"),
        });
        let running = &case["running"];
        let running = match running.is_null() {
            true => Value::Null,
            false => serde_json::from_str(&fill(&running.to_string()))?,
        };
        let server = Arc::new(Server::exporting(
            Machine::current(),
            json!({ "observability": observability }),
            running,
        )?);
        let url = fill(case["url"].as_str().context("no url")?);
        let input = json!({ "signal": case["signal"], "url": url });
        let asking = Arc::clone(&server);
        let call =
            tokio::spawn(async move { asking.call("server.checkOtlpEndpoint", input).await });
        if case["answer"]["timedOut"] == true {
            // Only once the server has the request: then the check is waiting.
            let mut received = seen(&web);
            while received.is_empty() {
                tokio::task::yield_now().await;
                received = seen(&web);
            }
            assert_eq!(json!(received), case["received"], "{}", case["url"]);
            server.clock.advance(Duration::from_secs(5)).await;
            assert_eq!(call.await??, case["answer"], "{}", case["url"]);
            continue;
        }
        assert_eq!(call.await??, case["answer"], "{}", case["url"]);
        assert_eq!(json!(seen(&web)), case["received"], "{}", case["url"]);
    }
    Ok(())
}
