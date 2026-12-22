//! The `AdapterCatalog`: one adapter for each configured instance whose driver
//! some feature has built.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use async_trait::async_trait;
use serde_json::Value;
use talia_contracts::{ProviderInstanceId, ServerSettings};
use talia_kernel::DriverList;
use talia_provider::{AdapterCatalog, InstanceMetadata, ProviderAdapter};

use crate::config::{self, Instance};

/// Where the server settings come from.
pub type Settings = Arc<dyn Fn() -> Arc<ServerSettings> + Send + Sync>;

/// The drivers, once every feature has registered.
pub type Drivers = Arc<dyn Fn() -> DriverList + Send + Sync>;

struct Built {
    /// The settings entry the adapter was built from.
    entry: talia_contracts::ProviderInstanceConfig,
    adapter: Arc<dyn ProviderAdapter>,
}

/// An adapter is kept as long as its instance's settings entry stays the same,
/// so a running session and a later lookup share it.
pub struct Adapters {
    settings: Settings,
    drivers: Drivers,
    built: Mutex<HashMap<ProviderInstanceId, Built>>,
}

impl Adapters {
    pub fn new(settings: Settings, drivers: Drivers) -> Self {
        Self {
            settings,
            drivers,
            built: Mutex::new(HashMap::new()),
        }
    }

    fn adapter(&self, instance: &Instance) -> Option<Arc<dyn ProviderAdapter>> {
        let drivers = (self.drivers)();
        let factory = drivers
            .0
            .iter()
            .find(|factory| factory.driver() == instance.driver())?;
        let mut built = self.built.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(kept) = built.get(&instance.id)
            && kept.entry == instance.entry
        {
            return Some(Arc::clone(&kept.adapter));
        }
        built.remove(&instance.id);
        let entry = serde_json::to_value(&instance.entry).ok()?;
        match factory.adapter(&instance.id, &entry) {
            Ok(adapter) => {
                built.insert(
                    instance.id.clone(),
                    Built {
                        entry: instance.entry.clone(),
                        adapter: Arc::clone(&adapter),
                    },
                );
                Some(adapter)
            }
            Err(error) => {
                tracing::warn!(instance = %instance.id.as_str(), %error, "no adapter for this provider instance");
                None
            }
        }
    }
}

#[async_trait]
impl AdapterCatalog for Adapters {
    async fn get(&self, instance: &ProviderInstanceId) -> Option<Arc<dyn ProviderAdapter>> {
        let instances = config::instances(&(self.settings)());
        let instance = instances.iter().find(|found| &found.id == instance)?;
        self.adapter(instance)
    }

    async fn instance_settings(&self, id: &ProviderInstanceId) -> Option<Value> {
        let instances = config::instances(&(self.settings)());
        let instance = instances.iter().find(|found| &found.id == id)?;
        let mut entry = serde_json::to_value(&instance.entry).ok()?;
        // The older settings switch an instance off outside its entry.
        entry["enabled"] = instance.enabled().into();
        Some(entry)
    }

    async fn metadata(&self, id: &ProviderInstanceId) -> Option<InstanceMetadata> {
        let instances = config::instances(&(self.settings)());
        let instance = instances.iter().find(|found| &found.id == id)?;
        let adapter = self.adapter(instance)?;
        Some(InstanceMetadata {
            driver: adapter.driver().clone(),
            continuation_key: adapter.continuation_key(),
            enabled: instance.enabled(),
        })
    }

    async fn list(&self) -> Vec<ProviderInstanceId> {
        config::instances(&(self.settings)())
            .into_iter()
            .filter(|instance| self.adapter(instance).is_some())
            .map(|instance| instance.id)
            .collect()
    }
}
