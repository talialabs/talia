//! Server settings (`serverSettings.ts`, `settingsSecrets.ts`): the
//! `settings.json` of the state folder and the secret files beside it.

mod atomic;
mod client;
mod config_part;
mod database;
mod decode;
mod file;
mod instances;
mod migrate;
mod schema;
mod secret_store;
mod service;
mod slots;
mod value;

use config_part::SettingsPart;

use std::sync::Arc;

use talia_app::{ConfigParts, Feature, Phase, Registry, ServerOptions};
use talia_contracts::ServerSettings;
use talia_kernel::SettingsReader;
use talia_store::Store;

pub use client::SettingsClient;
pub use decode::FileFailure;
pub use schema::MissingSchema;
pub use secret_store::{SecretError, SecretFiles};
pub use service::{SettingsError, SettingsService};
pub use slots::SECRET_REDACTED;

impl SettingsReader for SettingsService {
    fn current(&self) -> Arc<ServerSettings> {
        self.settings()
    }
}

/// Registers [`SettingsReader`] over `<state>/settings.json`.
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
        let part = service.clone();
        app.slot::<ConfigParts>()
            .0
            .push(Arc::new(SettingsPart(move || part.get().clone())));
        app.on_start(Phase::Configure, move |_shutdown| {
            let service = service.get().clone();
            async move {
                service.load().await?;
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
}
