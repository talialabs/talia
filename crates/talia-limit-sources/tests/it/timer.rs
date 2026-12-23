//! The timer's reads are made when the background policy asks for them
//! (`shouldRunScopeWork({ type: "provider-status" })`).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context as _, Result, anyhow};
use axum::response::IntoResponse;
use serde_json::json;
use talia_app::{Feature, Registry, assemble};
use talia_kernel::BackgroundWork;
use talia_limit_sources::LimitSourcesFeature;
use talia_prims::ManualClock;
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

use crate::{Around, NOW, Settings};

/// A policy that says what the test sets, and how often it was asked.
struct Policy {
    wants: AtomicBool,
    asked: watch::Sender<u32>,
}

impl BackgroundWork for Policy {
    fn host_work(&self) -> bool {
        true
    }

    fn status_work(&self, _: &str) -> bool {
        true
    }

    fn provider_work(&self, instance: Option<&str>) -> bool {
        assert_eq!(instance, None);
        self.asked.send_modify(|asked| *asked += 1);
        self.wants.load(Ordering::SeqCst)
    }
}

struct Policed(Arc<Policy>);

impl Feature for Policed {
    fn name(&self) -> &'static str {
        "policed"
    }

    fn register(&self, app: &mut Registry) {
        app.provides::<dyn BackgroundWork>(Arc::clone(&self.0) as _);
    }
}

async fn counted(counter: &mut watch::Receiver<u32>, count: u32) -> Result<()> {
    let reached = counter.wait_for(|counter| *counter >= count);
    let reached = tokio::time::timeout(Duration::from_secs(30), reached).await;
    reached.context("waited too long")??;
    Ok(())
}

#[tokio::test]
async fn the_timer_reads_when_the_policy_asks_whether_or_not_a_client_reads() -> Result<()> {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let origin = format!("http://{}", listener.local_addr()?);
    let (hits, mut read) = watch::channel(0_u32);
    let routes = axum::Router::new().fallback(move || {
        hits.send_modify(|hits| *hits += 1);
        async { r#"{"version":1,"accounts":[]}"#.into_response() }
    });
    tokio::spawn(async move { axum::serve(listener, routes).await });

    let settings = json!({
        "providerHealthRefreshInterval": 60_000,
        "usageLimitSources": { "own": { "kind": "http", "url": origin, "managementKey": "" } },
    });
    let clock = ManualClock::at(NOW);
    let around = Around {
        vault: None,
        clock: clock.clone(),
        settings: Arc::new(Settings(Mutex::new(Arc::new(serde_json::from_value(
            settings,
        )?)))),
    };
    let (asked, mut questions) = watch::channel(0_u32);
    let policy = Arc::new(Policy {
        wants: AtomicBool::new(false),
        asked,
    });
    let app = assemble(&[&around, &Policed(Arc::clone(&policy)), &LimitSourcesFeature])
        .map_err(|error| anyhow!("{error}"))?;
    let stop = CancellationToken::new();
    for (_, _, hook) in &app.start {
        hook(stop.clone())
            .await
            .map_err(|error| anyhow!("{error:?}"))?;
    }
    counted(&mut read, 1).await?;
    while clock.sleepers() == 0 {
        tokio::task::yield_now().await;
    }

    clock.advance(Duration::from_secs(60)).await;
    counted(&mut questions, 1).await?;
    assert_eq!(*read.borrow(), 1, "nobody asked for it");

    while clock.sleepers() == 0 {
        tokio::task::yield_now().await;
    }
    policy.wants.store(true, Ordering::SeqCst);
    clock.advance(Duration::from_secs(60)).await;
    counted(&mut read, 2).await?;
    stop.cancel();
    Ok(())
}
