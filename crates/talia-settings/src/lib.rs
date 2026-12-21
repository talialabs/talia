//! Server settings (`serverSettings.ts`, `settingsSecrets.ts`): the
//! `settings.json` of the state folder and the secret files beside it.

mod decode;
mod instances;
mod migrate;
mod schema;
mod secret_store;
mod service;
mod slots;
mod value;

use std::sync::Arc;

use talia_app::{Feature, Phase, Registry, ServerOptions};
use talia_contracts::ServerSettings;
use talia_kernel::SettingsReader;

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
        let options = app.needs::<ServerOptions>();
        let service = Arc::new(Lazy {
            options,
            service: std::sync::OnceLock::new(),
        });
        app.provides::<dyn SettingsReader>(service.clone());
        app.on_start(Phase::Configure, move |_shutdown| {
            let service = service.clone();
            async move {
                tokio::task::spawn_blocking(move || service.get().reload()).await??;
                Ok(())
            }
        });
    }
}

/// The service, built once the server's options are resolved.
struct Lazy {
    options: talia_app::Need<ServerOptions>,
    service: std::sync::OnceLock<SettingsService>,
}

impl Lazy {
    fn get(&self) -> &SettingsService {
        self.service
            .get_or_init(|| SettingsService::new(&self.options.get().state_dir))
    }
}

impl SettingsReader for Lazy {
    fn current(&self) -> Arc<ServerSettings> {
        self.get().settings()
    }
}
