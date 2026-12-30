//! The providers: which instances the server settings name, the adapter each
//! one runs on, and what the web app is told about them.

mod adapters;
mod auto;
pub mod cache;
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
pub use maintain::UPDATE;
pub use registry::{Network, Providers, health_interval};
pub use rpc::{Config, REFRESH, Refresh, Source};
pub use secrets::Carried;

use std::sync::{Arc, OnceLock};

use async_trait::async_trait;
use futures_util::stream::{self, BoxStream};
use serde::de::DeserializeOwned;
use serde_json::Value;
use talia_acp_registry::fetch::Https;
use talia_app::{
    ConfigParts, EnvironmentCapabilities, Feature, LimitSources, LoginPath, Phase, Registry,
    ServerOptions, Want,
};
use talia_claude::ClaudeModels;
use talia_contracts::{DateTimeUtc, ProviderInstanceId, RuntimeMode, SecretReference};
use talia_kernel::{
    AgentDownloads, BackgroundWork, BrokenRuntimes, CheckpointScopes, DriverList, Env,
    InstanceModes, InstanceUsage, ProviderSnapshot, ProviderSnapshots, RateLimitReports,
    SecretReader, Sessions, SettingsReader, UsageReading, WorktreeRestore,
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

fn decode<T: DeserializeOwned>(value: Value) -> Option<T> {
    serde_json::from_value(value)
        .inspect_err(|error| {
            tracing::warn!(%error, "a provider's snapshot has another shape than its contract");
        })
        .ok()
}

fn decoded(list: Vec<Value>) -> Vec<ProviderSnapshot> {
    list.into_iter().filter_map(decode).collect()
}

/// A thread in a mode its instance does not offer runs in the asking one.
#[async_trait]
impl InstanceModes for Snapshots {
    async fn supported_runtime_modes(&self, instance: &ProviderInstanceId) -> Vec<RuntimeMode> {
        let found = self.current().into_iter();
        let mut found = found.filter(|snapshot| snapshot.instance_id == *instance);
        let modes = found
            .next()
            .and_then(|snapshot| snapshot.supported_runtime_modes);
        modes.flatten().map_or_else(Vec::new, |modes| modes.0)
    }
}

#[async_trait]
impl ProviderSnapshots for Snapshots {
    fn current(&self) -> Vec<ProviderSnapshot> {
        decoded((self.0)().current())
    }

    fn usage(&self) -> Vec<InstanceUsage> {
        let usage = (self.0)().usage().into_iter();
        usage
            .filter_map(|of| {
                let reading = |(limits, partial)| {
                    let limits = decode(serde_json::to_value(limits).ok()?)?;
                    Some(UsageReading { limits, partial })
                };
                Some(InstanceUsage {
                    snapshot: decode(of.snapshot)?,
                    readings: of.readings.into_iter().filter_map(reading).collect(),
                    workspace: of.workspace.and_then(decode),
                    awaiting_first_check: of.awaiting_first_check,
                })
            })
            .collect()
    }

    fn changes(&self) -> BoxStream<'static, ()> {
        let changes = (self.0)().changes();
        Box::pin(stream::unfold(changes, |mut changes| async move {
            changes.changed().await.ok().map(|()| ((), changes))
        }))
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

    async fn refresh_usage(&self, instance: &ProviderInstanceId) {
        (self.0)()
            .refresh_limits(Some(instance.as_str()), true)
            .await;
    }

    fn restate(&self, instance: &ProviderInstanceId) {
        (self.0)().restate(instance.as_str());
    }

    fn rescan_workspace(&self, cwd: &str) {
        let (providers, cwd) = ((self.0)(), cwd.to_owned());
        tokio::spawn(async move { providers.rescan_workspace(&cwd).await });
    }

    fn rescan_instance_workspace(&self, instance: &ProviderInstanceId, cwd: &str) {
        let (providers, cwd) = ((self.0)(), cwd.to_owned());
        let instance = instance.to_string();
        tokio::spawn(async move { providers.rescan_instance_workspace(&instance, &cwd).await });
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

    async fn rescan_folder(
        &self,
        instance: &ProviderInstanceId,
        cwd: &str,
    ) -> Vec<ProviderSnapshot> {
        let providers = (self.0)();
        decoded(providers.refresh_folder(instance.as_str(), cwd, true).await)
    }
}

/// What turns report about an account's limits, for the list.
struct Reports(Source);

impl RateLimitReports for Reports {
    fn rate_limit(&self, instance: &ProviderInstanceId, info: &Value) {
        (self.0)().report_rate_limit(instance.as_str(), info);
    }
}

struct Refusals(Source);

#[async_trait]
impl BrokenRuntimes for Refusals {
    async fn refusal(&self, instance: &ProviderInstanceId) -> Option<String> {
        (self.0)().refusal(instance.as_str()).await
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
        app.slot::<EnvironmentCapabilities>().announce(&[
            "limitsReadAfterReset",
            "modelCatalogRefresh",
            "providerWorkspaceSnapshotsOnDemand",
        ]);
        // The slot exists even when no adapter crate fills it.
        app.slot::<DriverList>();
        let drivers: Drivers = {
            let drivers = app.needs::<DriverList>();
            Arc::new(move || DriverList::clone(drivers.get()))
        };
        let env = app.needs::<Env>();
        let options = app.needs::<ServerOptions>();
        let models = app.wants::<ClaudeModels>();
        let sources = app.wants::<dyn LimitSources>();
        let login = app.wants::<dyn LoginPath>();
        let downloads = app.wants::<dyn AgentDownloads>();
        let reader = app.wants::<dyn SettingsReader>();
        let worktrees = app.wants::<dyn WorktreeRestore>();
        let policy = app.wants::<dyn BackgroundWork>();
        let settings = settings_of(reader.clone());
        let secrets = app.wants::<dyn SecretReader>();
        let carried = Carried::default();
        let adapters = Adapters::new(Arc::clone(&settings), Arc::clone(&drivers), secrets.clone());
        app.provides::<dyn AdapterCatalog>(Arc::new(adapters.carrying(carried.clone())));
        let auto_settings = Arc::clone(&settings);
        // The server's clock and folders are only there once every feature has
        // registered.
        let built = OnceLock::new();
        let released = app.wants::<dyn Sessions>();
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
                let maintenance = Maintenance::new(registry, clock);
                maintenance.downloads_from(Arc::new(maintain::Downloaded(downloads.clone())));
                providers.look_for_releases(Arc::new(maintenance));
                providers.releases_sessions(released.clone());
                providers.carries(carried.clone());
                providers.keep_in(options.get().base_dir.join("caches"));
                providers.watch_network(Arc::new(registry::network));
                if let Some(policy) = policy.get() {
                    providers.follow_policy(Arc::clone(policy));
                }
                if let Some(worktrees) = worktrees.get() {
                    providers.know_worktrees(Arc::clone(worktrees));
                }
                if let Some(login) = login.get() {
                    providers.use_login_path(Arc::clone(login));
                }
                if let Some(sources) = sources.get() {
                    providers.use_limit_sources(Arc::clone(sources));
                }
                providers
            }))
        });
        serve(app, providers, auto_settings, reader);
    }
}

/// The methods, the list and the tasks of [`ProvidersFeature`] around
/// providers that are built already, so that a test can give them its own
/// machine and clock.
pub struct Around(pub Arc<Providers>);

impl Feature for Around {
    fn name(&self) -> &'static str {
        "providers"
    }

    fn register(&self, app: &mut Registry) {
        let reader = app.wants::<dyn SettingsReader>();
        let providers = Arc::clone(&self.0);
        serve(
            app,
            Arc::new(move || Arc::clone(&providers)),
            settings_of(reader.clone()),
            reader,
        );
    }
}

fn settings_of(reader: Want<dyn SettingsReader>) -> Settings {
    Arc::new(move || match reader.get() {
        Some(reader) => reader.current(),
        None => Arc::new(config::default_settings()),
    })
}

fn serve(
    app: &mut Registry,
    providers: Source,
    settings: Settings,
    reader: Want<dyn SettingsReader>,
) {
    app.provides::<dyn ProviderSnapshots>(Arc::new(Snapshots(Arc::clone(&providers))));
    app.provides::<dyn InstanceModes>(Arc::new(Snapshots(Arc::clone(&providers))));
    app.provides::<dyn RateLimitReports>(Arc::new(Reports(Arc::clone(&providers))));
    app.provides::<dyn BrokenRuntimes>(Arc::new(Refusals(Arc::clone(&providers))));
    let refresh = Refresh {
        providers: Arc::clone(&providers),
        checkpoints: app.wants::<dyn CheckpointScopes>(),
    };
    app.unary(REFRESH, refresh);
    let updates = Arc::new(maintain::Updates {
        sessions: app.wants::<dyn Sessions>(),
        runner: OnceLock::new(),
    });
    app.unary(
        maintain::UPDATE,
        maintain::Update {
            providers: Arc::clone(&providers),
            updates: Arc::clone(&updates),
        },
    );
    let stopping = Arc::clone(&updates);
    app.on_stop(move || {
        if let Some(runner) = stopping.runner.get() {
            runner.stop_installers();
        }
        async { Ok(()) }
    });
    auto::register(app, Arc::clone(&providers), updates, settings);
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
