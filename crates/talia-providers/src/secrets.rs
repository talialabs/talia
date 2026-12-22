//! The secrets an instance's settings entry names, put in before a driver reads
//! it (`ProviderInstanceRegistry.ts`, `readInstanceSecrets`). What comes out
//! holds them: it goes to the driver and is never logged or written.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use serde_json::Value;
use talia_contracts::{
    ProviderInstanceConfig, ProviderInstanceId, SecretReference, ServerSettings,
};
use talia_kernel::{
    SecretReader, carry_secret, drop_instance_secrets, instance_references, resolve_instance,
};
use talia_provider::Secret;

use crate::config::Instance;

/// The secrets `instance` names.
pub(crate) fn references(instance: &Instance) -> Vec<SecretReference> {
    let entry = serde_json::to_value(&instance.entry);
    entry.map_or_else(|_| Vec::new(), |entry| instance_references(&entry))
}

/// `None` when `entry` no longer reads as one.
fn placed(instance: &Instance, entry: Value) -> Option<Instance> {
    Some(Instance {
        id: instance.id.clone(),
        entry: serde_json::from_value(entry).ok()?,
    })
}

/// The instance with every reference left out, which asks nobody.
pub(crate) fn without(instance: &Instance) -> Instance {
    let left = serde_json::to_value(&instance.entry).ok();
    let left = left.and_then(|mut entry| {
        drop_instance_secrets(&mut entry);
        placed(instance, entry)
    });
    left.unwrap_or_else(|| {
        let mut bare = instance.clone();
        bare.entry.environment = None;
        bare.entry.config = None;
        bare
    })
}

/// The instance as its driver reads it. One that is off asks nobody.
///
/// # Errors
///
/// The names of the variables and fields whose secret cannot be read, or the
/// instance's when its entry does not read with them in.
pub(crate) async fn hydrate(
    reader: Option<&dyn SecretReader>,
    instance: &Instance,
) -> Result<Instance, Vec<String>> {
    if !instance.enabled() {
        return Ok(without(instance));
    }
    let failed = || vec![instance.id.as_str().to_owned()];
    let mut entry = serde_json::to_value(&instance.entry).map_err(|_| failed())?;
    let unreadable = resolve_instance(reader, &mut entry).await;
    if !unreadable.is_empty() {
        return Err(unreadable);
    }
    placed(instance, entry).ok_or_else(failed)
}

/// An entry as the settings keep it, and with its secrets in.
struct Entries {
    named: ProviderInstanceConfig,
    read: ProviderInstanceConfig,
}

/// The working instances that took a checked secret while another of theirs
/// cannot be read. Whoever builds them takes them from here: its own reading
/// fails.
#[derive(Clone, Default)]
pub struct Carried(Arc<Mutex<HashMap<ProviderInstanceId, Entries>>>);

impl Carried {
    fn held(&self) -> MutexGuard<'_, HashMap<ProviderInstanceId, Entries>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn keep(&self, instance: &Instance, read: ProviderInstanceConfig) {
        let named = instance.entry.clone();
        self.held()
            .insert(instance.id.clone(), Entries { named, read });
    }

    pub(crate) fn forget(&self, id: &ProviderInstanceId) {
        self.held().remove(id);
    }

    pub(crate) fn of(&self, instance: &Instance) -> Option<Instance> {
        let held = self.held();
        let entries = held.get(&instance.id)?;
        (entries.named == instance.entry).then(|| Instance {
            id: instance.id.clone(),
            entry: entries.read.clone(),
        })
    }
}

/// `read`, the entry of `instance` with its secrets in, with the value that
/// `reference` was just checked to have.
pub(crate) fn carried(
    instance: &Instance,
    read: &ProviderInstanceConfig,
    reference: &SecretReference,
    value: &Secret,
) -> Option<Instance> {
    let named = serde_json::to_value(&instance.entry).ok()?;
    let mut entry = serde_json::to_value(read).ok()?;
    carry_secret(&named, &mut entry, reference, value);
    placed(instance, entry)
}

/// What of the secret providers' settings can change what they answer: a label
/// cannot.
pub(crate) fn vaults(settings: &ServerSettings) -> Value {
    let mut vaults = serde_json::to_value(&settings.secret_providers).unwrap_or_default();
    for vault in vaults
        .as_object_mut()
        .into_iter()
        .flat_map(|all| all.values_mut())
    {
        if let Some(vault) = vault.as_object_mut() {
            vault.remove("label");
        }
    }
    vaults
}
