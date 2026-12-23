//! `SecretResolver.ts`: reads the secrets settings point at and holds each
//! read, a failed one too, for the server's life, so that rebuilding never asks
//! for another unlock. Held values are in memory only.

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, PoisonError};

use async_trait::async_trait;
use serde_json::Value;
use talia_contracts::SecretReference;
use talia_kernel::SecretReader;
use talia_provider::Secret;

use crate::definition::{ONE_PASSWORD, account, is_reference};
use crate::one_password::OnePassword;

/// The `secretProviders` of the settings as they are now.
pub type Providers = Box<dyn Fn() -> Value + Send + Sync>;

/// A provider and a reference of it.
type Key = (String, String);

struct Held {
    /// A provider whose config changed, such as to another account, is read
    /// again.
    account: String,
    value: Option<Secret>,
}

fn key(reference: &SecretReference) -> Key {
    (
        reference.provider.as_ref().to_owned(),
        reference.reference.as_ref().to_owned(),
    )
}

pub struct Resolver {
    providers: Providers,
    driver: OnePassword,
    held: Mutex<HashMap<Key, Held>>,
    /// One read at a time, so that a locked vault is asked once.
    reading: tokio::sync::Mutex<()>,
}

impl Resolver {
    pub(crate) fn new(providers: Providers, driver: OnePassword) -> Self {
        Self {
            providers,
            driver,
            held: Mutex::default(),
            reading: tokio::sync::Mutex::new(()),
        }
    }

    fn held(&self) -> MutexGuard<'_, HashMap<Key, Held>> {
        self.held.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// For each reference, the account to read it with. `None`: this build
    /// cannot read it, which is not held, so it is looked at again next time.
    fn plans(&self, references: &[SecretReference]) -> Vec<Option<String>> {
        let providers = (self.providers)();
        references
            .iter()
            .map(|reference| {
                let provider = providers.get(reference.provider.as_ref())?;
                (provider["kind"] == ONE_PASSWORD).then_some(())?;
                is_reference(ONE_PASSWORD, reference.reference.as_ref()).then_some(())?;
                account(&provider["config"]).map(str::to_owned)
            })
            .collect()
    }

    fn is_held(held: &HashMap<Key, Held>, key: &Key, account: &str) -> bool {
        held.get(key).is_some_and(|held| held.account == account)
    }

    /// Whether any of them has to be read.
    fn wants(&self, references: &[SecretReference], plans: &[Option<String>], fresh: bool) -> bool {
        let held = self.held();
        references.iter().zip(plans).any(|(reference, plan)| {
            plan.as_ref()
                .is_some_and(|account| fresh || !Self::is_held(&held, &key(reference), account))
        })
    }

    fn answer(
        &self,
        references: &[SecretReference],
        plans: &[Option<String>],
    ) -> Vec<Option<Secret>> {
        let held = self.held();
        references
            .iter()
            .zip(plans)
            .map(|(reference, plan)| {
                let account = plan.as_ref()?;
                let held = held.get(&key(reference))?;
                (held.account == *account).then(|| held.value.clone())?
            })
            .collect()
    }
}

#[async_trait]
impl SecretReader for Resolver {
    async fn read(&self, references: &[SecretReference], fresh: bool) -> Vec<Option<Secret>> {
        // What is held answers without the lock, so a read that waits for an
        // unlock never stalls one that need not.
        let plans = self.plans(references);
        if !self.wants(references, &plans, fresh) {
            return self.answer(references, &plans);
        }
        let _reading = self.reading.lock().await;
        let plans = self.plans(references);
        // The references to read, by provider, each once, in the order given.
        let mut wanted: Vec<(&str, &str, Vec<String>)> = Vec::new();
        {
            let held = self.held();
            for (reference, plan) in references.iter().zip(&plans) {
                let Some(account) = plan else { continue };
                if !fresh && Self::is_held(&held, &key(reference), account) {
                    continue;
                }
                let provider = reference.provider.as_ref();
                let named = reference.reference.as_ref().to_owned();
                match wanted.iter_mut().find(|group| group.0 == provider) {
                    Some(group) if !group.2.contains(&named) => group.2.push(named),
                    Some(_) => {}
                    None => wanted.push((provider, account, vec![named])),
                }
            }
        }
        let mut answered: HashMap<Key, Option<Secret>> = HashMap::new();
        for (provider, account, named) in wanted {
            let values = self.driver.read(account, &named).await;
            let mut held = self.held();
            for (named, value) in named.into_iter().zip(values) {
                let key = (provider.to_owned(), named);
                // A check that could not read leaves what is held alone.
                if !fresh || value.is_some() || !Self::is_held(&held, &key, account) {
                    let account = account.to_owned();
                    let value = value.clone();
                    held.insert(key.clone(), Held { account, value });
                }
                answered.insert(key, value);
            }
        }
        if !fresh {
            return self.answer(references, &plans);
        }
        let answered_of = |reference| answered.get(&key(reference)).cloned().flatten();
        references.iter().map(answered_of).collect()
    }

    async fn invalidate(&self, references: Option<&[SecretReference]>) {
        let _reading = self.reading.lock().await;
        let mut held = self.held();
        match references {
            Some(references) => {
                for reference in references {
                    held.remove(&key(reference));
                }
            }
            None => held.clear(),
        }
    }

    fn holds(&self, references: &[SecretReference]) -> bool {
        !self.wants(references, &self.plans(references), false)
    }

    fn label(&self, provider: &str) -> String {
        let providers = (self.providers)();
        let label = providers[provider]["label"].as_str();
        let label = label.map(talia_prims::js::trim);
        let label = label.filter(|label| !label.is_empty());
        label.unwrap_or(provider).to_owned()
    }
}
