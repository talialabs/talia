//! The providers: which instances the server settings name, the adapter each
//! one runs on, and what the web app is told about them.

mod adapters;
mod claude;
pub mod config;
mod disabled;
mod folders;
mod host;
mod maintain;
mod merge;
mod registry;
mod rpc;
mod secrets;
pub mod usage;

pub use adapters::{Adapters, Drivers, Settings};
pub use claude::read as claude_instance;
pub use host::{Host, Timeouts};
pub use registry::Providers;
pub use rpc::{Config, REFRESH, Refresh, Source};
pub use secrets::Carried;

use std::sync::{Arc, OnceLock};

use async_trait::async_trait;
use serde_json::Value;
use talia_acp_registry::fetch::Https;
use talia_app::{ConfigParts, EnvironmentCapabilities, Feature, Phase, Registry, ServerOptions};
use talia_claude::ClaudeModels;
use talia_contracts::{DateTimeUtc, ProviderInstanceId, SecretReference};
use talia_kernel::{
    DriverList, Env, ProviderSnapshot, ProviderSnapshots, RateLimitReports, SecretReader, Sessions,
    SettingsReader,
};
use talia_maintenance::Maintenance;
use talia_provider::{AdapterCatalog, McpSessions, Secret};
use tokio_util::sync::CancellationToken;

/// Epoch milliseconds as `Date.toISOString` writes them.
fn iso(millis: i64) -> String {
    DateTimeUtc::from_epoch_millis(millis)
        .unwrap_or_default()
        .to_string()
}

/// The list for the server's own use.
struct Snapshots(Source);

fn decoded(list: Vec<Value>) -> Vec<ProviderSnapshot> {
    let decode = |snapshot| match serde_json::from_value(snapshot) {
        Ok(snapshot) => Some(snapshot),
        Err(error) => {
            tracing::warn!(%error, "a provider's snapshot has another shape than its contract");
            None
        }
    };
    list.into_iter().filter_map(decode).collect()
}

#[async_trait]
impl ProviderSnapshots for Snapshots {
    fn current(&self) -> Vec<ProviderSnapshot> {
        decoded((self.0)().current())
    }

    async fn refresh(&self, instance: &ProviderInstanceId) -> Vec<ProviderSnapshot> {
        let providers = (self.0)();
        decoded(providers.refresh(Some(instance.as_str())).await)
    }

    async fn account_changed(&self, instance: &ProviderInstanceId) {
        (self.0)().account_changed(instance.as_str()).await;
    }

    async fn secret_checked(&self, reference: &SecretReference, value: &Secret) {
        (self.0)().secret_checked(reference, value).await;
    }

    fn restate(&self, instance: &ProviderInstanceId) {
        (self.0)().restate(instance.as_str());
    }

    async fn refresh_folder(
        &self,
        instance: &ProviderInstanceId,
        cwd: &str,
    ) -> Vec<ProviderSnapshot> {
        let providers = (self.0)();
        decoded(
            providers
                .refresh_folder(instance.as_str(), cwd, false)
                .await,
        )
    }
}

/// What turns report about an account's limits, for the list.
struct Reports(Source);

impl RateLimitReports for Reports {
    fn rate_limit(&self, instance: &ProviderInstanceId, info: &Value) {
        (self.0)().report_rate_limit(instance.as_str(), info);
    }
}

/// Registers the adapter catalog, the `providers` config part and
/// `server.refreshProviders`.
pub struct ProvidersFeature;

impl Feature for ProvidersFeature {
    fn name(&self) -> &'static str {
        "providers"
    }

    fn register(&self, app: &mut Registry) {
        app.slot::<EnvironmentCapabilities>()
            .announce(&["providerWorkspaceSnapshotsOnDemand", "modelCatalogRefresh"]);
        // The slot exists even when no adapter crate fills it.
        app.slot::<DriverList>();
        let drivers: Drivers = {
            let drivers = app.needs::<DriverList>();
            Arc::new(move || DriverList::clone(drivers.get()))
        };
        let env = app.needs::<Env>();
        let options = app.needs::<ServerOptions>();
        let models = app.wants::<ClaudeModels>();
        let reader = app.wants::<dyn SettingsReader>();
        let settings: Settings = {
            let reader = reader.clone();
            Arc::new(move || match reader.get() {
                Some(reader) => reader.current(),
                None => Arc::new(config::default_settings()),
            })
        };
        let secrets = app.wants::<dyn SecretReader>();
        let carried = Carried::default();
        let adapters = Adapters::new(Arc::clone(&settings), Arc::clone(&drivers), secrets.clone());
        app.provides::<dyn AdapterCatalog>(Arc::new(adapters.carrying(carried.clone())));
        // The server's clock and folders are only there once every feature has
        // registered.
        let built = OnceLock::new();
        let sessions = app.wants::<dyn Sessions>();
        let released = sessions.clone();
        let providers: Source = Arc::new(move || {
            Arc::clone(built.get_or_init(|| {
                let mut host = Host::current(options.get().state_dir.clone());
                if let Some(shared) = models.get() {
                    host.models = Arc::clone(shared);
                }
                let env = env.clone();
                let (settings, drivers) = (Arc::clone(&settings), Arc::clone(&drivers));
                let clock = Arc::clone(&env.get().clock);
                let providers = Providers::new(
                    host,
                    settings,
                    drivers,
                    move || Arc::clone(&env.get().clock),
                    secrets.clone(),
                );
                let registry = Arc::new(Https::default());
                providers.look_for_releases(Arc::new(Maintenance::new(registry, clock)));
                providers.releases_sessions(released.clone());
                providers.carries(carried.clone());
                providers
            }))
        });
        app.provides::<dyn ProviderSnapshots>(Arc::new(Snapshots(Arc::clone(&providers))));
        app.provides::<dyn RateLimitReports>(Arc::new(Reports(Arc::clone(&providers))));
        app.unary(REFRESH, Refresh(Arc::clone(&providers)));
        app.unary(
            maintain::UPDATE,
            maintain::Update {
                providers: Arc::clone(&providers),
                sessions,
                runner: OnceLock::new(),
            },
        );
        let mcp = app.wants::<McpSessions>();
        app.slot::<ConfigParts>()
            .0
            .push(Arc::new(Config(Arc::clone(&providers), mcp)));
        app.on_start(Phase::Background, move |stop: CancellationToken| {
            let providers = providers();
            // Every instance is checked from here on; turns wait for that.
            providers.expect_probes();
            let reader = reader.clone();
            async move {
                tokio::spawn(providers.run(reader.get().cloned(), stop));
                Ok(())
            }
        });
    }
}
