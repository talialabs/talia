//! The catalog built from the driver list and the settings.

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_contracts::{ProviderDriverKind, ProviderInstanceId, ServerSettings};
use talia_kernel::{Cause, DriverFactory, DriverList, cause};
use talia_model::{ModelSelection, ProviderCapabilities};
use talia_provider::{
    AdapterCatalog, AdapterError, OpenAdapterSession, OpenSession, ProviderAdapter,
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
        "broken": {"driver": "claudeAgent", "config": {"binaryPath": 1}},
    }}))));
    let shared = Arc::clone(&current);
    let drivers = DriverList(vec![factory.clone()]);
    let catalog = Adapters::new(
        Arc::new(move || Arc::clone(&shared.lock().unwrap())),
        Arc::new(move || drivers.clone()),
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

/// Secrets are filled in by whoever reads the settings, so a changed one shows;
/// an instance that the older settings switch off says so.
#[tokio::test]
async fn an_instances_settings_are_those_a_process_is_started_with() {
    let current = settings(json!({
        "providers": {"codex": {"enabled": false}},
        "providerInstances": {"work": {"driver": "claudeAgent", "config": {"homePath": "/h"}}},
    }));
    let catalog = Adapters::new(
        Arc::new(move || Arc::clone(&current)),
        Arc::new(DriverList::default),
    );
    let work = catalog.instance_settings(&id("work")).await.unwrap();
    assert_eq!(work["config"]["homePath"], "/h");
    assert_eq!(work["enabled"], true);
    let codex = catalog.instance_settings(&id("codex")).await.unwrap();
    assert_eq!(codex["enabled"], false);
    assert!(catalog.instance_settings(&id("nobody")).await.is_none());
}
