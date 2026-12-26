//! Server settings (`serverSettings.ts`, `settingsSecrets.ts`): the
//! `settings.json` of the state folder and the secret files beside it.

mod atomic;
mod background;
mod client;
mod config_part;
mod database;
mod decode;
mod error;
mod file;
mod instances;
mod keybindings;
mod mcp;
mod migrate;
mod patch;
mod schema;
mod secret_check;
mod secret_store;
mod service;
mod slots;
mod sparse;
mod take_in;
mod take_keys;
mod value;
mod watch;
mod write;

use std::sync::Arc;

use async_trait::async_trait;
use futures_util::stream::BoxStream;
use serde_json::Value;
use talia_app::{
    ConfigParts, EnvironmentCapabilities, Feature, Phase, Registry, RpcError, RpcRequest,
    ServerOptions,
};
use talia_contracts::{ProjectId, ServerSettings};
use talia_kernel::{
    Cause, DeviceHostFilter, KeysToTake, ProjectSettings, ProjectSettingsChange, ProviderSnapshots,
    SecretReader, SettingsReader, SettingsTaken, SettingsWriter, SignInStore, secret_reference,
};
use talia_store::Store;

use config_part::SettingsPart;
use keybindings::{Keybindings, KeybindingsPart, Method};

pub use atomic::write_atomically;
pub use client::{SettingsClient, redact_url};
pub use decode::FileFailure;
pub use error::ServerSettingsError;
pub use schema::MissingSchema;
pub use secret_store::{SecretError, SecretFiles};
pub use service::{SettingsError, SettingsService, file_failure, file_settings};
pub use slots::SECRET_REDACTED;

/// Registers [`SettingsReader`] and [`ProjectSettings`] over
/// `<state>/settings.json`, `server.getSettings` and `server.updateSettings`;
/// keeps `<state>/keybindings.json` for `server.upsertKeybinding` and
/// `server.removeKeybinding`; and gives both to the config item.
pub struct Settings;

impl Feature for Settings {
    fn name(&self) -> &'static str {
        "settings"
    }

    fn register(&self, app: &mut Registry) {
        app.slot::<EnvironmentCapabilities>().announce(&[
            "projectSettingsOverrides",
            "projectProviderInstanceOverrides",
            "environmentName",
            "environmentIcon",
            "secretSourceCheck",
            "agentMcpServerUpdates",
            // A save of an edited generator must not bring a removed one back.
            "textGeneratorUpdates",
        ]);
        let service = Arc::new(Lazy {
            options: app.needs::<ServerOptions>(),
            database: app.wants::<Store>(),
            service: std::sync::OnceLock::new(),
            keybindings: std::sync::OnceLock::new(),
        });
        app.provides::<dyn SettingsReader>(service.clone());
        app.provides::<dyn ProjectSettings>(service.clone());
        app.provides::<dyn SettingsWriter>(service.clone());
        app.provides::<dyn SignInStore>(service.clone());
        let part = service.clone();
        app.slot::<ConfigParts>()
            .0
            .push(Arc::new(SettingsPart(move || part.get().clone())));
        let part = service.clone();
        app.slot::<ConfigParts>()
            .0
            .push(Arc::new(KeybindingsPart(move || {
                part.keybindings().clone()
            })));
        for (name, method) in [
            ("server.upsertKeybinding", Method::Upsert),
            ("server.removeKeybinding", Method::Remove),
        ] {
            let service = service.clone();
            app.unary(name, move |request: RpcRequest| {
                let keybindings = service.keybindings().clone();
                async move { keybindings.call(method, &request.payload).await }
            });
        }
        let secrets = app.wants::<dyn SecretReader>();
        let providers = app.wants::<dyn ProviderSnapshots>();
        app.unary("server.checkSecretSource", move |request: RpcRequest| {
            let (secrets, providers) = (secrets.clone(), providers.clone());
            async move {
                let reference = secret_reference(&request.payload["source"])
                    .ok_or_else(|| RpcError::Die("Expected a secret reference.".to_owned()))?;
                let secrets = secrets.get().map(|reader| &**reader);
                let providers = providers.get().map(|providers| &**providers);
                Ok(secret_check::check(secrets, providers, &reference).await)
            }
        });
        let get = service.clone();
        app.unary("server.getSettings", move |request: RpcRequest| {
            let service = get.get().clone();
            async move {
                let client = SettingsClient::from_query(&request.session.query);
                service.client_settings(client).map_err(|error| {
                    let error = ServerSettingsError::loading(&error, service.path());
                    RpcError::Fail(error.wire())
                })
            }
        });
        let update = service.clone();
        let device_hosts = app.wants::<dyn DeviceHostFilter>();
        app.unary("server.updateSettings", move |mut request: RpcRequest| {
            let service = update.get().clone();
            let device_hosts = device_hosts.get().cloned();
            async move {
                // As upstream, before anything is saved.
                let patch = request.payload.get_mut("patch");
                if let Some(filter) = device_hosts
                    && let Some(Value::Array(hosts)) =
                        patch.and_then(|patch| patch.get_mut("deviceHosts"))
                {
                    *hosts = filter.remote_hosts(std::mem::take(hosts)).await;
                }
                let client = SettingsClient::from_query(&request.session.query);
                service.update(&request.payload, client).await
            }
        });
        let swept = service.clone();
        app.on_start(Phase::Background, move |_| {
            let service = swept.get().clone();
            async move {
                service.sweep_project_settings().await;
                Ok(())
            }
        });
        app.on_start(Phase::Configure, move |shutdown| {
            let keybindings = service.keybindings().clone();
            let service = service.get().clone();
            async move {
                // Each file is seen before it is read.
                let keybindings_file = watch::Watched::new(keybindings.path());
                let started = keybindings.clone();
                // As upstream: without keybindings the server still starts.
                if let Err(error) = tokio::task::spawn_blocking(move || started.start()).await {
                    tracing::warn!(%error, "failed to start the keybindings");
                }
                let settings_file = watch::Watched::new(service.path());
                service.load().await?;
                tokio::spawn(watch::watch(
                    service,
                    settings_file,
                    keybindings,
                    keybindings_file,
                    shutdown,
                ));
                Ok(())
            }
        });
    }
}

/// The service, built once the services it asks for are resolved.
struct Lazy {
    options: talia_app::Need<ServerOptions>,
    database: talia_app::Want<Store>,
    service: std::sync::OnceLock<Arc<SettingsService>>,
    keybindings: std::sync::OnceLock<Arc<Keybindings>>,
}

impl Lazy {
    fn get(&self) -> &Arc<SettingsService> {
        self.service.get_or_init(|| {
            let service = SettingsService::new(&self.options.get().state_dir);
            Arc::new(match self.database.get() {
                Some(database) => service.with_database(database.clone()),
                None => service,
            })
        })
    }
}

impl Lazy {
    fn keybindings(&self) -> &Arc<Keybindings> {
        self.keybindings
            .get_or_init(|| Arc::new(Keybindings::new(&self.options.get().state_dir)))
    }
}

impl SettingsReader for Lazy {
    fn current(&self) -> Arc<ServerSettings> {
        self.get().settings()
    }

    fn changes(&self) -> BoxStream<'static, ()> {
        self.get().changes()
    }

    fn values(&self) -> BoxStream<'static, Arc<ServerSettings>> {
        self.get().values()
    }
}

#[async_trait]
impl SignInStore for Lazy {
    async fn save_sign_in(
        &self,
        kind: &str,
        host: &str,
        session: Option<String>,
        replacing: Option<String>,
    ) -> Result<Option<String>, Cause> {
        self.get()
            .save_sign_in(kind, host, session, replacing)
            .await
            .map_err(talia_kernel::cause)
    }
}

#[async_trait]
impl SettingsWriter for Lazy {
    async fn update(&self, patch: Value) -> Result<Arc<ServerSettings>, Cause> {
        let updated = self.get().patch(&patch).await;
        updated.map_err(talia_kernel::cause)?;
        Ok(self.get().settings())
    }

    async fn update_project_mcp_server(
        &self,
        project: &str,
        name: &str,
        server: Option<Value>,
    ) -> Result<Arc<ServerSettings>, Cause> {
        let updated = self.get().update_project_mcp_server(project, name, server);
        updated.await.map_err(talia_kernel::cause)?;
        Ok(self.get().settings())
    }

    async fn take_in(
        &self,
        state: &std::path::Path,
        projects: &std::collections::BTreeMap<String, String>,
        before: &std::collections::BTreeSet<String>,
        keys: Option<KeysToTake<'_>>,
    ) -> Result<SettingsTaken, Cause> {
        take_in::take_in(
            self.get(),
            self.keybindings(),
            state,
            projects,
            before,
            keys,
        )
        .await
    }

    fn api_keys(&self, settings: &Value, copy: &Value) -> Vec<String> {
        take_keys::paths(settings, copy)
    }

    async fn hold_pulls(&self, projects: &[String]) -> Result<bool, Cause> {
        let held = self.get().hold_pulls(projects.to_vec()).await;
        held.map_err(talia_kernel::cause)
    }
}

#[async_trait]
impl ProjectSettings for Lazy {
    async fn update(
        &self,
        project_id: &ProjectId,
        change: ProjectSettingsChange,
    ) -> Result<(), Cause> {
        self.get()
            .update_project(project_id.as_str(), change)
            .await
            .map_err(talia_kernel::cause)
    }

    async fn clear(&self, project_id: &ProjectId) -> Result<(), Cause> {
        self.get()
            .clear_project(project_id.as_str())
            .await
            .map_err(talia_kernel::cause)
    }
}
