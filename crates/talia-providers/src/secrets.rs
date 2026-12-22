//! The secrets an instance's settings entry names, put in before a driver reads
//! it (`ProviderInstanceRegistry.ts`, `readInstanceSecrets`). What comes out
//! holds them: it goes to the driver and is never logged or written.

use serde_json::Value;
use talia_contracts::{SecretReference, ServerSettings};
use talia_kernel::{SecretReader, drop_instance_secrets, instance_references, resolve_instance};

use crate::config::Instance;

/// The secrets `instance` names.
pub(crate) fn references(instance: &Instance) -> Vec<SecretReference> {
    let entry = serde_json::to_value(&instance.entry);
    entry.map_or_else(|_| Vec::new(), |entry| instance_references(&entry))
}

fn placed(instance: &Instance, entry: Value) -> Instance {
    Instance {
        id: instance.id.clone(),
        entry: serde_json::from_value(entry).unwrap_or_else(|_| instance.entry.clone()),
    }
}

/// The instance with every reference left out, which asks nobody.
pub(crate) fn without(instance: &Instance) -> Instance {
    let Ok(mut entry) = serde_json::to_value(&instance.entry) else {
        return instance.clone();
    };
    drop_instance_secrets(&mut entry);
    placed(instance, entry)
}

/// The instance as its driver reads it. One that is off asks nobody.
///
/// # Errors
///
/// The names of the variables and fields whose secret cannot be read.
pub(crate) async fn hydrate(
    reader: Option<&dyn SecretReader>,
    instance: &Instance,
) -> Result<Instance, Vec<String>> {
    if !instance.enabled() {
        return Ok(without(instance));
    }
    let Ok(mut entry) = serde_json::to_value(&instance.entry) else {
        return Ok(instance.clone());
    };
    let unreadable = resolve_instance(reader, &mut entry).await;
    if unreadable.is_empty() {
        Ok(placed(instance, entry))
    } else {
        Err(unreadable)
    }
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
