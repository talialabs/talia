//! The providers: which instances the server settings name, the adapter each
//! one runs on, and what the web app is told about them.

mod adapters;
pub mod config;

pub use adapters::{Adapters, Drivers, Settings};

use std::sync::Arc;

use talia_app::{Feature, Registry};
use talia_kernel::{DriverList, SettingsReader};
use talia_provider::AdapterCatalog;

/// Registers the adapter catalog.
pub struct ProvidersFeature;

impl Feature for ProvidersFeature {
    fn name(&self) -> &'static str {
        "providers"
    }

    fn register(&self, app: &mut Registry) {
        // The slot exists even when no adapter crate fills it.
        app.slot::<DriverList>();
        let drivers = app.needs::<DriverList>();
        let settings = app.wants::<dyn SettingsReader>();
        let settings: Settings = Arc::new(move || match settings.get() {
            Some(reader) => reader.current(),
            None => Arc::new(config::default_settings()),
        });
        let adapters = Adapters::new(
            settings,
            Arc::new(move || DriverList::clone(drivers.get())),
        );
        app.provides::<dyn AdapterCatalog>(Arc::new(adapters));
    }
}
