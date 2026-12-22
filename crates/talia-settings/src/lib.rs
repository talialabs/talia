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
mod sparse;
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
use keybindings::{Keybindings, KeybindingsPart, Method};

pub use client::SettingsClient;
pub use decode::FileFailure;
pub use error::ServerSettingsError;
pub use schema::MissingSchema;
pub use secret_store::{SecretError, SecretFiles};
pub use service::{SettingsError, SettingsService};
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
        let service = Arc::new(Lazy {
            options: app.needs::<ServerOptions>(),
            database: app.wants::<Store>(),
            service: std::sync::OnceLock::new(),
            keybindings: std::sync::OnceLock::new(),
        });
        app.provides::<dyn SettingsReader>(service.clone());
        app.provides::<dyn ProjectSettings>(service.clone());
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
            let keybindings = service.keybindings().clone();
            let service = service.get().clone();
            async move {
                start_keybindings(keybindings, shutdown.clone()).await;
                // Seen before the read, so that no later edit goes unnoticed.
                let path = service.path().to_owned();
                let seen = watch::fingerprint(&path);
                service.load().await?;
                tokio::spawn(watch::watch(path, seen, shutdown, async move || {
                    if let Err(error) = service.revalidate().await {
                        tracing::warn!(%error, "failed to read changed settings");
                    }
                }));
                Ok(())
            }
        });
    }
}

/// As upstream: without keybindings the server still starts.
async fn start_keybindings(
    keybindings: Arc<Keybindings>,
    shutdown: tokio_util::sync::CancellationToken,
) {
    let path = keybindings.path().to_owned();
    // Seen before the start's own write: the edit of another process during it
    // is then not missed.
    let seen = watch::fingerprint(&path);
    let started = keybindings.clone();
    if let Err(error) = tokio::task::spawn_blocking(move || started.start()).await {
        tracing::warn!(%error, "failed to start the keybindings");
    }
    tokio::spawn(watch::watch(path, seen, shutdown, async move || {
        let changed = keybindings.clone();
        if let Err(error) = tokio::task::spawn_blocking(move || changed.revalidate()).await {
            tracing::warn!(%error, "failed to read changed keybindings");
        }
    }));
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
