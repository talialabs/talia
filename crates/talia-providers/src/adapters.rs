//! The `AdapterCatalog`: one adapter for each configured instance whose driver
//! some feature has built.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use async_trait::async_trait;
use serde_json::Value;
use talia_app::Want;
use talia_contracts::{ProviderInstanceId, ServerSettings};
use talia_kernel::{DriverList, SecretReader};
use talia_provider::{AdapterCatalog, InstanceMetadata, ProviderAdapter, adapter_missing};

use crate::config::{self, Instance};
use crate::secrets::{self, Carried, LastRead, Remembered};

/// Where the server settings come from.
pub type Settings = Arc<dyn Fn() -> Arc<ServerSettings> + Send + Sync>;

/// The drivers, once every feature has registered.
pub type Drivers = Arc<dyn Fn() -> DriverList + Send + Sync>;

struct Built {
    /// The settings entry the adapter was built from, as the settings keep it.
    entry: talia_contracts::ProviderInstanceConfig,
    /// And with the secrets it names put in.
    hydrated: talia_contracts::ProviderInstanceConfig,
    adapter: Arc<dyn ProviderAdapter>,
}

/// An adapter is kept as long as its instance's settings entry, and the secrets
/// that names, stay the same, so a running session and a later lookup share it.
pub struct Adapters {
    settings: Settings,
    drivers: Drivers,
    secrets: Want<dyn SecretReader>,
    carried: Carried,
    built: Mutex<HashMap<ProviderInstanceId, Built>>,
    last: LastRead,
}

impl Adapters {
    pub fn new(settings: Settings, drivers: Drivers, secrets: Want<dyn SecretReader>) -> Self {
        Self {
            settings,
            drivers,
            secrets,
            carried: Carried::default(),
            built: Mutex::new(HashMap::new()),
            last: LastRead::default(),
        }
    }

    /// Takes from `carried` what the registry read when this cannot.
    #[must_use]
    pub fn carrying(mut self, carried: Carried) -> Self {
        self.carried = carried;
        self
    }

    /// The instance as the settings have it now.
    fn configured(&self, id: &ProviderInstanceId) -> Option<Instance> {
        let instances = config::instances(&(self.settings)());
        instances.into_iter().find(|found| &found.id == id)
    }

    /// `instance` with its secrets in, a vault that cannot answer standing as
    /// it did, else as the registry read it.
    async fn read(&self, instance: &Instance) -> Result<Instance, Vec<String>> {
        let reader = self.secrets.get().map(|reader| Remembered {
            reader: &**reader,
            last: &self.last,
        });
        let reader = reader.as_ref().map(|one| one as &dyn SecretReader);
        let read = secrets::hydrate(reader, instance).await;
        read.or_else(|names| self.carried.of(instance).ok_or(names))
    }

    /// Whether reading what `instance` names could wait for its vault.
    fn waits(&self, instance: &Instance) -> bool {
        let named = secrets::references(instance);
        instance.enabled()
            && !named.is_empty()
            && self
                .secrets
                .get()
                .is_some_and(|reader| !reader.holds(&named))
    }

    /// The adapter built from the entry `instance` has now.
    fn kept(&self, instance: &Instance) -> Option<Arc<dyn ProviderAdapter>> {
        let built = self.built.lock().unwrap_or_else(PoisonError::into_inner);
        let kept = built.get(&instance.id)?;
        (kept.entry == instance.entry).then(|| Arc::clone(&kept.adapter))
    }

    /// `None` when no driver builds the instance, or a secret it names cannot
    /// be read and none is built yet.
    async fn adapter(&self, instance: &Instance) -> Option<Arc<dyn ProviderAdapter>> {
        // A working instance is not kept waiting while its secrets are read
        // again.
        if self.waits(instance)
            && let Some(kept) = self.kept(instance)
        {
            return Some(kept);
        }
        let mut instance = instance.clone();
        let hydrated = loop {
            if secrets::references(&instance).is_empty() {
                break Ok(instance.clone());
            }
            let hydrated = self.read(&instance).await;
            // The settings may have changed while a vault was waited for.
            let now = self.configured(&instance.id)?;
            if now == instance {
                break hydrated;
            }
            instance = now;
        };
        let drivers = (self.drivers)();
        let factory = drivers
            .0
            .iter()
            .find(|factory| factory.driver() == instance.driver())?;
        let mut built = self.built.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(kept) = built.get(&instance.id)
            && kept.entry == instance.entry
        {
            // A reading that failed leaves a working instance with what it holds.
            let changed = hydrated
                .as_ref()
                .is_ok_and(|hydrated| hydrated.entry != kept.hydrated);
            if !changed {
                return Some(Arc::clone(&kept.adapter));
            }
        }
        built.remove(&instance.id);
        let hydrated = hydrated.ok()?.entry;
        let entry = serde_json::to_value(&hydrated).ok()?;
        match factory.adapter(&instance.id, &entry) {
            Ok(adapter) => {
                built.insert(
                    instance.id.clone(),
                    Built {
                        entry: instance.entry.clone(),
                        hydrated,
                        adapter: Arc::clone(&adapter),
                    },
                );
                Some(adapter)
            }
            Err(error) => {
                let id = instance.id.as_str();
                // What a driver says about an entry may repeat what is in it.
                if secrets::references(&instance).is_empty() {
                    tracing::warn!(instance = %id, %error, "no adapter for this provider instance");
                } else {
                    tracing::warn!(instance = %id, "no adapter for this provider instance");
                }
                None
            }
        }
    }
}

#[async_trait]
impl AdapterCatalog for Adapters {
    async fn get(&self, instance: &ProviderInstanceId) -> Option<Arc<dyn ProviderAdapter>> {
        let instance = self.configured(instance)?;
        self.adapter(&instance).await
    }

    fn missing(&self, id: &ProviderInstanceId) -> String {
        let configured = self.configured(id);
        let driver = configured.as_ref().map_or(id.as_str(), |one| one.driver());
        adapter_missing(id, driver)
    }

    /// With its secrets in, so that a rotated one is a change like any other.
    async fn instance_settings(&self, id: &ProviderInstanceId) -> Option<Value> {
        let instance = self.configured(id)?;
        // One whose secrets never read stands as it is written.
        let entry = match secrets::references(&instance).is_empty() {
            true => instance.entry,
            false => {
                let read = self.read(&instance).await;
                read.map_or(instance.entry, |read| read.entry)
            }
        };
        serde_json::to_value(&entry).ok()
    }

    async fn metadata(&self, id: &ProviderInstanceId) -> Option<InstanceMetadata> {
        let instance = self.configured(id)?;
        let adapter = self.adapter(&instance).await?;
        Some(InstanceMetadata {
            driver: adapter.driver().clone(),
            continuation_key: adapter.continuation_key(),
            enabled: instance.enabled(),
        })
    }

    async fn list(&self) -> Vec<ProviderInstanceId> {
        let instances = config::instances(&(self.settings)());
        let mut built = Vec::new();
        for instance in instances {
            // One whose secrets are still being read is listed once they are:
            // the others do not wait for its vault. The registry reads them.
            if self.waits(&instance) && self.kept(&instance).is_none() {
                continue;
            }
            if self.adapter(&instance).await.is_some() {
                built.push(instance.id);
            }
        }
        built
    }
}
