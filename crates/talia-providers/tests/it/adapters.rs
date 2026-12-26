//! The catalog built from the driver list and the settings.

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use futures_util::FutureExt as _;
use serde_json::{Value, json};
use talia_app::Want;
use talia_contracts::{ProviderDriverKind, ProviderInstanceId, SecretReference, ServerSettings};
use talia_kernel::{Cause, DriverFactory, DriverList, SecretReader, cause};
use talia_model::{ModelSelection, ProviderCapabilities};
use talia_provider::{
    AdapterCatalog, AdapterError, OpenAdapterSession, OpenSession, ProviderAdapter, Secret,
    SelectionTransition,
};
use talia_providers::Adapters;

struct Adapter {
    instance: ProviderInstanceId,
    driver: ProviderDriverKind,
}

#[async_trait]
impl ProviderAdapter for Adapter {
    fn instance_id(&self) -> &ProviderInstanceId {
        &self.instance
    }
    fn driver(&self) -> &ProviderDriverKind {
        &self.driver
    }
    async fn capabilities(&self) -> Result<ProviderCapabilities, AdapterError> {
        Err(self.unsupported())
    }
    async fn plan_selection_transition(
        &self,
        _current: &ModelSelection,
        _target: &ModelSelection,
        _session: &ProviderCapabilities,
    ) -> Result<SelectionTransition, AdapterError> {
        Err(self.unsupported())
    }
    async fn open_session(&self, _input: OpenSession) -> Result<OpenAdapterSession, AdapterError> {
        Err(self.unsupported())
    }
}

impl Adapter {
    fn unsupported(&self) -> AdapterError {
        AdapterError::Capabilities {
            driver: self.driver.clone(),
            cause: None,
        }
    }
}

#[derive(Default)]
struct Factory {
    built: Mutex<Vec<(String, Value)>>,
}

impl DriverFactory for Factory {
    fn driver(&self) -> &'static str {
        "claudeAgent"
    }
    fn adapter(
        &self,
        instance: &ProviderInstanceId,
        config: &Value,
    ) -> Result<Arc<dyn ProviderAdapter>, Cause> {
        self.built
            .lock()
            .unwrap()
            .push((instance.as_str().to_owned(), config.clone()));
        if config["config"]["binaryPath"] == 1 {
            return Err(cause(std::io::Error::other("no such path")));
        }
        Ok(Arc::new(Adapter {
            instance: instance.clone(),
            driver: ProviderDriverKind::new("claudeAgent").unwrap(),
        }))
    }
}

fn settings(value: Value) -> Arc<ServerSettings> {
    Arc::new(serde_json::from_value(value).unwrap())
}

fn id(text: &str) -> ProviderInstanceId {
    ProviderInstanceId::new(text).unwrap()
}

#[tokio::test]
async fn one_adapter_for_each_instance_of_a_built_driver() {
    let factory = Arc::new(Factory::default());
    let current = Arc::new(Mutex::new(settings(json!({"providerInstances": {
        "work": {"driver": "claudeAgent", "enabled": false, "config": {"homePath": "/h"}},
        "codex_work": {"driver": "codex"},
        "pilot": {"driver": "githubCopilot"},
        "broken": {"driver": "claudeAgent", "config": {"binaryPath": 1}},
    }}))));
    let shared = Arc::clone(&current);
    let drivers = DriverList(vec![factory.clone()]);
    let catalog = Adapters::new(
        Arc::new(move || Arc::clone(&shared.lock().unwrap())),
        Arc::new(move || drivers.clone()),
        Want::absent(),
    );

    let listed: Vec<String> = catalog
        .list()
        .await
        .iter()
        .map(|id| id.as_str().to_owned())
        .collect();
    assert_eq!(listed, ["work", "claudeAgent"]);
    let first = catalog.get(&id("work")).await.unwrap();
    assert!(Arc::ptr_eq(
        &first,
        &catalog.get(&id("work")).await.unwrap()
    ));
    assert!(catalog.get(&id("codex_work")).await.is_none());
    assert!(catalog.get(&id("broken")).await.is_none());
    assert!(catalog.get(&id("nobody")).await.is_none());
    // An account of an agent that only another app runs is told by its driver.
    assert!(catalog.get(&id("pilot")).await.is_none());
    let told = catalog.missing(&id("pilot"));
    assert!(told.contains("this GitHub Copilot account"), "{told}");
    let told = catalog.missing(&id("codex_work"));
    assert!(told.ends_with("is registered for codex_work."), "{told}");
    assert_eq!(
        factory.built.lock().unwrap()[0],
        (
            "work".to_owned(),
            json!({"driver": "claudeAgent", "enabled": false, "config": {"homePath": "/h"}})
        )
    );

    let work = catalog.metadata(&id("work")).await.unwrap();
    assert!(!work.enabled);
    assert_eq!(work.continuation_key, "claudeAgent:instance:work");
    let built_in = catalog.metadata(&id("claudeAgent")).await.unwrap();
    assert!(built_in.enabled);
    assert!(catalog.metadata(&id("codex_work")).await.is_none());

    *current.lock().unwrap() = settings(json!({"providerInstances": {
        "work": {"driver": "claudeAgent", "config": {"homePath": "/other"}},
    }}));
    let rebuilt = catalog.get(&id("work")).await.unwrap();
    assert!(!Arc::ptr_eq(&first, &rebuilt));
}

/// A vault that holds what the test puts there, under one reference.
#[derive(Default)]
struct Vault(Mutex<Option<&'static str>>);

#[async_trait]
impl SecretReader for Vault {
    async fn read(&self, references: &[SecretReference], _: bool) -> Vec<Option<Secret>> {
        let held = *self.0.lock().unwrap();
        references.iter().map(|_| held.map(Secret::new)).collect()
    }

    async fn invalidate(&self, _: Option<&[SecretReference]>) {}

    fn label(&self, provider: &str) -> String {
        provider.to_owned()
    }
}

/// A vault that waits to be unlocked and never is.
struct Waiting;

#[async_trait]
impl SecretReader for Waiting {
    async fn read(&self, _: &[SecretReference], _: bool) -> Vec<Option<Secret>> {
        std::future::pending().await
    }

    async fn invalidate(&self, _: Option<&[SecretReference]>) {}

    fn holds(&self, _: &[SecretReference]) -> bool {
        false
    }

    fn label(&self, provider: &str) -> String {
        provider.to_owned()
    }
}

#[tokio::test]
async fn a_vault_that_waits_holds_up_no_other_instance() {
    let current = settings(json!({"providerInstances": {"work": {
        "driver": "claudeAgent",
        "environment": [{"name": "KEY", "value": "", "sensitive": true,
                         "secret": {"provider": "vault", "reference": "key"}}],
    }}}));
    let drivers = DriverList(vec![Arc::new(Factory::default())]);
    let catalog = Adapters::new(
        Arc::new(move || Arc::clone(&current)),
        Arc::new(move || drivers.clone()),
        Want::ready(Arc::new(Waiting) as Arc<dyn SecretReader>),
    );

    let listed = catalog.list().now_or_never().expect("no wait");
    assert_eq!(listed, [id("claudeAgent")]);
    assert!(catalog.get(&id("claudeAgent")).now_or_never().is_some());
}

/// A vault that answers once it is unlocked.
#[derive(Default)]
struct Locked(tokio::sync::Notify);

#[async_trait]
impl SecretReader for Locked {
    async fn read(&self, references: &[SecretReference], _: bool) -> Vec<Option<Secret>> {
        self.0.notified().await;
        references
            .iter()
            .map(|_| Some(Secret::new("made-up")))
            .collect()
    }

    async fn invalidate(&self, _: Option<&[SecretReference]>) {}

    fn label(&self, provider: &str) -> String {
        provider.to_owned()
    }
}

#[tokio::test]
async fn a_slow_read_does_not_bring_old_settings_back() {
    let entry = |home: &str| {
        settings(json!({"providerInstances": {"work": {
            "driver": "claudeAgent",
            "environment": [{"name": "KEY", "value": "", "sensitive": true,
                             "secret": {"provider": "vault", "reference": "key"}}],
            "config": {"homePath": home},
        }}}))
    };
    let current = Arc::new(Mutex::new(entry("/before")));
    let factory = Arc::new(Factory::default());
    let drivers = DriverList(vec![factory.clone()]);
    let vault = Arc::new(Locked::default());
    let shared = Arc::clone(&current);
    let catalog = Adapters::new(
        Arc::new(move || Arc::clone(&shared.lock().unwrap())),
        Arc::new(move || drivers.clone()),
        Want::ready(Arc::clone(&vault) as Arc<dyn SecretReader>),
    );

    let work = id("work");
    let mut asked = std::pin::pin!(catalog.get(&work));
    assert!(asked.as_mut().now_or_never().is_none());
    *current.lock().unwrap() = entry("/after");
    vault.0.notify_one();
    // The new entry is read too.
    assert!(asked.as_mut().now_or_never().is_none());
    vault.0.notify_one();
    assert!(asked.await.is_some());

    let built = factory.built.lock().unwrap();
    assert_eq!(built.len(), 1);
    assert_eq!(built[0].1["config"]["homePath"], "/after");
}

#[tokio::test]
async fn an_adapter_is_built_with_the_secrets_its_instance_names() {
    let factory = Arc::new(Factory::default());
    let current = settings(json!({"providerInstances": {"work": {
        "driver": "claudeAgent",
        "environment": [{"name": "KEY", "value": "", "sensitive": true,
                         "secret": {"provider": "vault", "reference": "key"}}],
    }}}));
    let drivers = DriverList(vec![factory.clone()]);
    let vault = Arc::new(Vault::default());
    let catalog = Adapters::new(
        Arc::new(move || Arc::clone(&current)),
        Arc::new(move || drivers.clone()),
        Want::ready(Arc::clone(&vault) as Arc<dyn SecretReader>),
    );
    let built = |index: usize| factory.built.lock().unwrap()[index].1["environment"][0].clone();
    let value = |value: &str| json!({"name": "KEY", "value": value, "sensitive": true});

    assert!(catalog.get(&id("work")).await.is_none());
    assert!(factory.built.lock().unwrap().is_empty());

    *vault.0.lock().unwrap() = Some("one");
    let first = catalog.get(&id("work")).await.unwrap();
    assert_eq!(built(0), value("one"));

    // A vault that locks again does not take a working instance away.
    *vault.0.lock().unwrap() = None;
    let kept = catalog.get(&id("work")).await.unwrap();
    assert!(Arc::ptr_eq(&first, &kept));

    *vault.0.lock().unwrap() = Some("two");
    let rebuilt = catalog.get(&id("work")).await.unwrap();
    assert!(!Arc::ptr_eq(&first, &rebuilt));
    assert_eq!(built(1), value("two"));
}

/// The entry as it is written, so that a change of any of it can be seen; a
/// built-in instance that is not written has one too.
#[tokio::test]
async fn an_instances_settings_are_its_entry() {
    let current = settings(json!({"providerInstances": {
        "work": {"driver": "claudeAgent", "enabled": false, "config": {"homePath": "/h"}},
    }}));
    let catalog = Adapters::new(
        Arc::new(move || Arc::clone(&current)),
        Arc::new(DriverList::default),
        Want::absent(),
    );
    assert_eq!(
        catalog.instance_settings(&id("work")).await,
        Some(json!({"driver": "claudeAgent", "enabled": false, "config": {"homePath": "/h"}}))
    );
    assert_eq!(
        catalog.instance_settings(&id("codex")).await,
        Some(json!({"driver": "codex"}))
    );
    assert_eq!(catalog.instance_settings(&id("nobody")).await, None);
}

/// A vault that holds a value, is locked (`None`), or has not answered yet,
/// and then never does.
struct Turning(Mutex<(Option<&'static str>, bool)>);

#[async_trait]
impl SecretReader for Turning {
    async fn read(&self, references: &[SecretReference], _: bool) -> Vec<Option<Secret>> {
        let (value, answers) = *self.0.lock().unwrap();
        if !answers {
            std::future::pending::<()>().await;
        }
        references.iter().map(|_| value.map(Secret::new)).collect()
    }

    async fn invalidate(&self, _: Option<&[SecretReference]>) {}

    fn holds(&self, _: &[SecretReference]) -> bool {
        self.0.lock().unwrap().1
    }

    fn label(&self, provider: &str) -> String {
        provider.to_owned()
    }
}

/// What a session is compared with: the entry with its secrets in, which a
/// locked or slow vault leaves as it was.
#[tokio::test]
async fn a_locked_or_slow_vault_is_no_change_of_an_instances_settings() {
    let current = settings(json!({"providerInstances": {"work": {
        "driver": "claudeAgent",
        "environment": [{"name": "KEY", "value": "", "sensitive": true,
                         "secret": {"provider": "vault", "reference": "key"}}],
    }}}));
    let vault = Arc::new(Turning(Mutex::new((Some("one"), true))));
    let turn = |value, answers| *vault.0.lock().unwrap() = (value, answers);
    let catalog = Adapters::new(
        Arc::new(move || Arc::clone(&current)),
        Arc::new(DriverList::default),
        Want::ready(Arc::clone(&vault) as Arc<dyn SecretReader>),
    );

    let first = catalog.instance_settings(&id("work")).await.unwrap();
    assert_eq!(first["environment"][0]["value"], "one");
    for (value, answers) in [(None, true), (None, false), (Some("one"), true)] {
        turn(value, answers);
        let now = catalog.instance_settings(&id("work")).now_or_never();
        assert_eq!(now.expect("no wait"), Some(first.clone()), "{value:?}");
    }
    turn(Some("two"), true);
    let rotated = catalog.instance_settings(&id("work")).await.unwrap();
    assert_eq!(rotated["environment"][0]["value"], "two");
}
