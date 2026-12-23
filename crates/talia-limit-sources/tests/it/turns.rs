//! A read or a redemption waits for the one under way. A caller that leaves
//! while it waits has asked for nothing (upstream drops the waiting call).

use std::sync::Arc;

use anyhow::{Context as _, Result};
use axum::http::{Method, StatusCode, Uri};
use axum::response::IntoResponse as _;
use futures_util::future::{BoxFuture, FutureExt as _, poll_immediate};
use serde_json::json;
use talia_app::LimitSources;
use tokio::sync::{Semaphore, mpsc};

use crate::Started;

const LIST: &str = "GET /v0/management/auth-files";

/// Has `act` wait behind the first read and then leave, lets the hub answer,
/// and counts how often the hub's accounts were listed.
async fn listed_after_leaving(
    act: fn(Arc<dyn LimitSources>) -> BoxFuture<'static, ()>,
) -> Result<usize> {
    // A hub that answers once it is let to, and tells what it is asked.
    let (asks, mut asked) = mpsc::unbounded_channel();
    let open = Arc::new(Semaphore::new(0));
    let gate = Arc::clone(&open);
    let hub = axum::Router::new().fallback(move |method: Method, uri: Uri| {
        let (asks, gate) = (asks.clone(), Arc::clone(&gate));
        async move {
            let request = format!("{method} {}", uri.path());
            let listing = request == LIST;
            let _ = asks.send(request);
            let _open = gate.acquire().await;
            if !listing {
                return StatusCode::NOT_FOUND.into_response();
            }
            let account = json!({ "id": "a", "auth_index": "1", "provider": "codex" });
            json!({ "files": [account] }).to_string().into_response()
        }
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let url = format!("http://{}", listener.local_addr()?);
    tokio::spawn(async move { axum::serve(listener, hub).await });

    let source = json!({ "kind": "cliproxy", "url": url, "managementKey": "hub-key" });
    let started = Started::on(json!({ "hub": source })).await?;
    // The first read has the turn, and waits for the hub.
    let first = asked.recv().await.context("nothing asked")?;
    let mut waiting = act(Arc::clone(&started.sources));
    assert!(poll_immediate(&mut waiting).await.is_none());
    drop(waiting);
    open.add_permits(1_000);
    // In line behind whatever was left there.
    started.sources.refresh().await;

    let mut requests = vec![first];
    while let Ok(request) = asked.try_recv() {
        requests.push(request);
    }
    Ok(requests.iter().filter(|request| *request == LIST).count())
}

#[tokio::test]
async fn a_read_that_waits_is_dropped_with_its_caller() -> Result<()> {
    let listed = listed_after_leaving(|sources| async move { sources.refresh().await }.boxed());
    // The first read and the last.
    assert_eq!(listed.await?, 2);
    Ok(())
}

#[tokio::test]
async fn a_redemption_that_waits_is_dropped_with_its_caller() -> Result<()> {
    let listed = listed_after_leaving(|sources| {
        async move {
            let payload = json!({ "sourceId": "hub", "accountId": "a", "creditId": "c" });
            let _ = sources.consume_reset_credit(payload).await;
        }
        .boxed()
    });
    // A redemption lists the accounts too.
    assert_eq!(listed.await?, 2);
    Ok(())
}
