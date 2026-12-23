//! What the rest of a server provides to the agents' tools: the settings, what
//! the providers say of themselves, and who may look at threads.

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use axum::http::StatusCode;
use axum::http::request::Parts;
use axum::response::{IntoResponse as _, Response};
use serde_json::{Value, json};
use talia_app::{ClientSession, RpcError};
use talia_auth::{Connection, SessionCheck, TicketUse};
use talia_kernel::{ProviderSnapshot, ProviderSnapshots, SettingsReader};
use talia_model::*;

/// The settings upstream had: every agent of the case enabled, and the case's
/// own.
pub struct Settings(Arc<ServerSettings>);

impl Settings {
    pub fn of(answer: &Value) -> Self {
        let agents = answer["providers"].as_object().unwrap().iter();
        let agents = agents.map(|(instance, agent)| {
            let agent = json!({ "driver": agent["driver"], "enabled": true });
            (instance.clone(), agent)
        });
        let mut settings = json!({ "providerInstances": Value::Object(agents.collect()) });
        for (key, value) in answer["settings"].as_object().into_iter().flatten() {
            settings[key] = value.clone();
        }
        Self(Arc::new(serde_json::from_value(settings).unwrap()))
    }
}

impl Settings {
    /// Every agent of the case switched off.
    pub fn off(answer: &Value) -> Self {
        let mut settings = serde_json::to_value(&*Self::of(answer).0).unwrap();
        for agent in settings["providerInstances"]
            .as_object_mut()
            .unwrap()
            .values_mut()
        {
            agent["enabled"] = json!(false);
        }
        Self(Arc::new(serde_json::from_value(settings).unwrap()))
    }
}

impl SettingsReader for Settings {
    fn current(&self) -> Arc<ServerSettings> {
        self.0.clone()
    }
}

/// The agents as the case lists them. `onScan` is what they are once a folder
/// has been scanned.
pub struct Catalog {
    now: Mutex<Vec<ProviderSnapshot>>,
    scanned: Option<Vec<ProviderSnapshot>>,
    /// What a check of one instance finds.
    checked: Vec<ProviderSnapshot>,
}

impl Catalog {
    pub fn of(answer: &Value) -> Self {
        let catalog = answer.get("catalog").cloned().unwrap_or(json!([]));
        let scanned = answer.get("onScan").cloned();
        let checked = answer.get("onRefresh").cloned().unwrap_or(json!([]));
        Self {
            now: Mutex::new(serde_json::from_value(catalog).unwrap()),
            scanned: scanned.map(|scanned| serde_json::from_value(scanned).unwrap()),
            checked: serde_json::from_value(checked).unwrap(),
        }
    }
}

#[async_trait]
impl ProviderSnapshots for Catalog {
    fn current(&self) -> Vec<ProviderSnapshot> {
        self.now.lock().unwrap().clone()
    }
    async fn refresh(&self, instance: &ProviderInstanceId) -> Vec<ProviderSnapshot> {
        let is_it = |found: &&ProviderSnapshot| found.instance_id == *instance;
        if let Some(checked) = self.checked.iter().find(is_it) {
            let mut now = self.now.lock().unwrap();
            for entry in now.iter_mut().filter(|it| it.instance_id == *instance) {
                entry.clone_from(checked);
            }
        }
        self.current()
    }
    async fn refresh_folder(
        &self,
        _instance: &ProviderInstanceId,
        _cwd: &str,
    ) -> Vec<ProviderSnapshot> {
        if let Some(scanned) = &self.scanned {
            self.now.lock().unwrap().clone_from(scanned);
        }
        self.current()
    }
}

/// No client connects here.
pub struct NoClients;

#[async_trait]
impl SessionCheck for NoClients {
    async fn authenticate(&self, _: &Parts) -> Result<ClientSession, Response> {
        panic!("no client connects here")
    }
    async fn authenticate_for(
        &self,
        parts: &Parts,
        scope: talia_contracts::AuthEnvironmentScope,
    ) -> Result<ClientSession, Response> {
        let session = self.authenticate(parts).await?;
        if session.has_scope(scope.as_str()) {
            Ok(session)
        } else {
            Err(StatusCode::FORBIDDEN.into_response())
        }
    }

    async fn authenticate_upgrade(
        &self,
        _: &Parts,
        _: TicketUse,
    ) -> Result<ClientSession, Response> {
        panic!("no client connects here")
    }
    fn authorize(&self, _: &ClientSession, _: &str, _: &Value) -> Result<(), RpcError> {
        panic!("no client connects here")
    }
    async fn connected(&self, _: &ClientSession) -> Connection {
        panic!("no client connects here")
    }
}
