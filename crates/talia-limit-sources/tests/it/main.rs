//! The feature as the server assembles it.

mod keys;
mod resets;
mod sources;
mod timer;
mod tls;
mod turns;

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use anyhow::{Context as _, Result, anyhow};
use futures_util::StreamExt as _;
use futures_util::stream::BoxStream;
use serde_json::{Value, json};
use talia_app::{ConfigParts, Feature, LimitSources, Registry, RpcRequest, Want, assemble};
use talia_contracts::ServerSettings;
use talia_kernel::testing::CountingUuids;
use talia_kernel::{Env, HubResets, SecretReader, SettingsReader};
use talia_limit_sources::LimitSourcesFeature;
use talia_prims::ManualClock;
use tokio_util::sync::{CancellationToken, DropGuard};

/// 2026-12-22T00:00:00.000Z
const NOW: i64 = 1_797_897_600_000;

struct Settings(Mutex<Arc<ServerSettings>>);

impl SettingsReader for Settings {
    fn current(&self) -> Arc<ServerSettings> {
        Arc::clone(&self.0.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

/// What the rest of the server gives the feature.
struct Around {
    clock: ManualClock,
    settings: Arc<Settings>,
    vault: Option<Arc<dyn SecretReader>>,
}

impl Feature for Around {
    fn name(&self) -> &'static str {
        "around"
    }

    fn register(&self, app: &mut Registry) {
        app.provides::<Env>(Arc::new(Env {
            clock: Arc::new(self.clock.clone()),
            uuids: Arc::new(CountingUuids::default()),
        }));
        app.provides::<dyn SettingsReader>(Arc::clone(&self.settings) as _);
        if let Some(vault) = &self.vault {
            app.provides::<dyn SecretReader>(Arc::clone(vault));
        }
    }
}

/// What the other features get of the sources.
struct Probe(Arc<Mutex<Option<Seen>>>);

struct Seen {
    parts: ConfigParts,
    sources: Want<dyn LimitSources>,
    resets: Want<dyn HubResets>,
}

impl Feature for Probe {
    fn name(&self) -> &'static str {
        "probe"
    }

    fn register(&self, app: &mut Registry) {
        let parts = app.slot::<ConfigParts>().clone();
        let sources = app.wants::<dyn LimitSources>();
        let resets = app.wants::<dyn HubResets>();
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = Some(Seen {
            parts,
            sources,
            resets,
        });
    }
}

/// The feature, started on these sources. It stops when this is dropped.
struct Started {
    sources: Arc<dyn LimitSources>,
    resets: Arc<dyn HubResets>,
    clock: ManualClock,
    events: BoxStream<'static, Value>,
    _stop: DropGuard,
}

impl Started {
    async fn on(sources: Value) -> Result<Self> {
        Self::with(sources, None).await
    }

    /// The same in a server that has secret providers.
    async fn with(sources: Value, vault: Option<Arc<dyn SecretReader>>) -> Result<Self> {
        let settings = json!({
            "providerHealthRefreshInterval": 0,
            "usageLimitSources": sources,
        });
        let clock = ManualClock::at(NOW);
        let around = Around {
            vault,
            clock: clock.clone(),
            settings: Arc::new(Settings(Mutex::new(Arc::new(serde_json::from_value(
                settings,
            )?)))),
        };
        let seen = Arc::new(Mutex::new(None));
        let probe = Probe(Arc::clone(&seen));
        let app = assemble(&[&around, &LimitSourcesFeature, &probe])
            .map_err(|error| anyhow!("{error}"))?;
        let seen = seen.lock().unwrap_or_else(PoisonError::into_inner).take();
        let seen = seen.context("not registered")?;
        let session = RpcRequest::local("subscribeServerConfig", json!({})).session;
        let input = json!({ "usageLimitSources": true });
        let part = seen.parts.0.first().context("no config part")?;
        let events = part.events(&session, &input);
        let stop = CancellationToken::new();
        for (_, _, hook) in &app.start {
            hook(stop.clone())
                .await
                .map_err(|error| anyhow!("{error:?}"))?;
        }
        Ok(Self {
            sources: Arc::clone(seen.sources.get().context("no sources")?),
            resets: Arc::clone(seen.resets.get().context("no resets")?),
            clock,
            events,
            _stop: stop.drop_guard(),
        })
    }

    /// The first list of sources that has any.
    async fn read(&mut self) -> Result<Value> {
        loop {
            let event = tokio::time::timeout(Duration::from_secs(30), self.events.next()).await;
            let event = event?.context("the events ended")?;
            if event["payload"]["sources"] != json!([]) {
                return Ok(event["payload"]["sources"].clone());
            }
        }
    }
}
