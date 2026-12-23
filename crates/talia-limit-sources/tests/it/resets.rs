//! When a limit behind a hub opens again, as a run that hit it asks
//! (`UsageLimitResetFallback`).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use anyhow::{Result, anyhow};
use axum::http::{StatusCode, Uri};
use axum::response::IntoResponse as _;
use serde_json::json;
use talia_contracts::ProviderDriverKind;
use tokio::sync::Semaphore;

use crate::{NOW, Started};

/// A hub with one Codex account, which answers what it is told to.
#[derive(Default)]
struct Hub {
    used: AtomicU64,
    stalls: AtomicBool,
    asked: AtomicU64,
}

async fn serve(hub: Arc<Hub>) -> Result<String> {
    // Never let in: a request that waits here waits for good.
    let never = Arc::new(Semaphore::new(0));
    let app = axum::Router::new().fallback(move |uri: Uri| {
        let (hub, never) = (Arc::clone(&hub), Arc::clone(&never));
        async move {
            hub.asked.fetch_add(1, Ordering::SeqCst);
            if hub.stalls.load(Ordering::SeqCst) {
                let _never = never.acquire().await;
            }
            let account = json!({ "id": "a", "auth_index": "1", "provider": "codex" });
            let window = json!({
                "used_percent": hub.used.load(Ordering::SeqCst),
                "reset_at": NOW / 1000 + 7200,
                "limit_window_seconds": 18_000,
            });
            let usage = json!({ "rate_limit": { "primary_window": window } });
            let body = match uri.path() {
                "/v0/management/auth-files" => json!({ "files": [account] }),
                "/v0/management/auth-files/models" => json!({ "models": [{ "id": "gpt-5" }] }),
                "/v0/management/api-call" => {
                    json!({ "status_code": 200, "body": usage.to_string() })
                }
                _ => return StatusCode::NOT_FOUND.into_response(),
            };
            body.to_string().into_response()
        }
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let origin = format!("http://{}", listener.local_addr()?);
    tokio::spawn(async move { axum::serve(listener, app).await });
    Ok(origin)
}

#[tokio::test]
async fn a_spent_hub_says_when_it_opens_again() -> Result<()> {
    let hub = Arc::new(Hub::default());
    hub.used.store(50, Ordering::SeqCst);
    let origin = serve(Arc::clone(&hub)).await?;
    let source = json!({ "kind": "cliproxy", "url": origin, "managementKey": "hub-key" });
    let mut started = Started::on(json!({ "hub": source })).await?;
    started.read().await?;
    let codex = ProviderDriverKind::new("codex").map_err(|error| anyhow!("{error}"))?;

    // Spent since it was last read: it is read again first.
    hub.used.store(100, Ordering::SeqCst);
    let found = started
        .resets
        .reset_at(&codex, &origin, Some("gpt-5"))
        .await;
    assert_eq!(found.as_deref(), Some("2026-12-22T02:00:00.000Z"));

    // Only the hub at the instance's address serves its turns.
    let asked = hub.asked.load(Ordering::SeqCst);
    let elsewhere = started
        .resets
        .reset_at(&codex, "http://127.0.0.1:2", Some("gpt-5"))
        .await;
    assert_eq!(elsewhere, None);
    assert_eq!(hub.asked.load(Ordering::SeqCst), asked);

    // A hub that no longer answers holds the end of a turn up for five
    // seconds, after which what is known counts.
    hub.stalls.store(true, Ordering::SeqCst);
    let sleepers = started.clock.sleepers();
    let resets = Arc::clone(&started.resets);
    let waiting = tokio::spawn(async move { resets.reset_at(&codex, &origin, None).await });
    tokio::time::timeout(Duration::from_secs(30), async {
        while started.clock.sleepers() <= sleepers {
            tokio::task::yield_now().await;
        }
    })
    .await?;
    started.clock.advance(Duration::from_secs(5)).await;
    let found = tokio::time::timeout(Duration::from_secs(5), waiting).await??;
    assert_eq!(found.as_deref(), Some("2026-12-22T02:00:00.000Z"));
    Ok(())
}
