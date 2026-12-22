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
mod migrate;
mod patch;
mod schema;
mod secret_store;
mod service;
mod slots;
mod value;
mod watch;
mod write;

use std::sync::Arc;

use async_trait::async_trait;
use futures_util::stream::BoxStream;
use talia_app::{ConfigParts, Feature, Phase, Registry, RpcError, RpcRequest, ServerOptions};
use talia_contracts::{ProjectId, ServerSettings};
use talia_kernel::{Cause, ProjectSettings, ProjectSettingsChange, SettingsReader};
use talia_store::Store;

use config_part::SettingsPart;

pub use client::SettingsClient;
pub use decode::FileFailure;
pub use error::ServerSettingsError;
pub use schema::MissingSchema;
pub use secret_store::{SecretError, SecretFiles};
pub use service::{SettingsError, SettingsService};
pub use slots::SECRET_REDACTED;

/// Registers [`SettingsReader`] and [`ProjectSettings`] over
/// `<state>/settings.json`, `server.getSettings`, `server.updateSettings` and
/// the settings of the config item, and writes the default `keybindings.json`
/// into a state folder that has none.
pub struct Settings;

impl Feature for Settings {
    fn name(&self) -> &'static str {
        "settings"
    }

    fn register(&self, app: &mut Registry) {
        let service = Arc::new(Lazy {
            options: app.needs::<ServerOptions>(),
            database: app.wants::<Store>(),
            service: std::sync::OnceLock::new(),
        });
        app.provides::<dyn SettingsReader>(service.clone());
        app.provides::<dyn ProjectSettings>(service.clone());
        let part = service.clone();
        app.slot::<ConfigParts>()
            .0
            .push(Arc::new(SettingsPart(move || part.get().clone())));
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
        app.unary("server.updateSettings", move |request: RpcRequest| {
            let service = update.get().clone();
            async move {
                let client = SettingsClient::from_query(&request.session.query);
                service.update(&request.payload, client).await
            }
        });
        app.on_start(Phase::Configure, move |shutdown| {
            let state_dir = service.options.get().state_dir.clone();
            let service = service.get().clone();
            async move {
                // As upstream: without keybindings the server still starts.
                let written = tokio::task::spawn_blocking(move || {
                    keybindings::write_defaults_if_missing(&state_dir)
                })
                .await
                .map_err(std::io::Error::other)
                .and_then(|written| written);
                if let Err(error) = written {
                    tracing::warn!(%error, "failed to write the default keybindings");
                }
                // Seen before the read, so that no later edit goes unnoticed.
                let seen = watch::fingerprint(service.path());
                service.load().await?;
                tokio::spawn(watch::watch(service, seen, shutdown));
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

impl SettingsReader for Lazy {
    fn current(&self) -> Arc<ServerSettings> {
        self.get().settings()
    }

    fn changes(&self) -> BoxStream<'static, ()> {
        self.get().changes()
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
