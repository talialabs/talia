//! The driver as the server sees it: `CodexDriver.ts` and `makeCodexAdapter`.

use std::sync::{Arc, OnceLock, PoisonError, RwLock};

use async_trait::async_trait;
use serde_json::Value;
use talia_kernel::{Cause, DriverFactory};
use talia_model::*;
use talia_provider::{
    AdapterError, OpenAdapterSession, OpenSession, ProviderAdapter, SelectionTransition,
};

use crate::host::Host;
use crate::session;
use crate::settings::{Instance, parse_instance};

pub(crate) const DRIVER: &str = "codex";

pub(crate) fn driver() -> ProviderDriverKind {
    ProviderDriverKind::try_from(DRIVER.to_owned()).expect("the name is not blank")
}

/// A protocol error, the kind upstream wraps its own findings in.
pub(crate) fn protocol(detail: impl Into<String>) -> AdapterError {
    AdapterError::Protocol {
        driver: driver(),
        detail: detail.into(),
        reason: None,
        payload: None,
        cause: None,
    }
}

/// `CodexProviderCapabilities`.
pub fn capabilities() -> &'static ProviderCapabilities {
    static CAPABILITIES: OnceLock<ProviderCapabilities> = OnceLock::new();
    CAPABILITIES.get_or_init(|| {
        serde_json::from_str(include_str!("../data/capabilities.json"))
            .expect("the embedded capabilities are generated and tested")
    })
}

pub struct CodexFactory {
    host: Host,
}

impl CodexFactory {
    pub fn new(host: Host) -> Self {
        Self { host }
    }
}

impl DriverFactory for CodexFactory {
    fn driver(&self) -> &'static str {
        DRIVER
    }

    fn adapter(
        &self,
        instance: &ProviderInstanceId,
        config: &Value,
    ) -> Result<Arc<dyn ProviderAdapter>, Cause> {
        let (settings, variables) = parse_instance(config).map_err(talia_kernel::cause)?;
        let home = &self.host.home;
        let settings = Instance::new(settings, &variables, &self.host.process_env, home);
        Ok(Arc::new(CodexAdapter(Arc::new(Adapter {
            id: instance.clone(),
            driver: driver(),
            instance: settings,
            models: RwLock::default(),
            host: self.host.clone(),
        }))))
    }
}

/// What all sessions of an instance share.
pub(crate) struct Adapter {
    pub id: ProviderInstanceId,
    pub driver: ProviderDriverKind,
    pub instance: Instance,
    /// The models of the provider list, for the defaults of their options.
    models: RwLock<Arc<Vec<Value>>>,
    pub host: Host,
}

impl Adapter {
    pub fn models(&self) -> Arc<Vec<Value>> {
        let models = self.models.read().unwrap_or_else(PoisonError::into_inner);
        Arc::clone(&models)
    }
}

struct CodexAdapter(Arc<Adapter>);

#[async_trait]
impl ProviderAdapter for CodexAdapter {
    fn instance_id(&self) -> &ProviderInstanceId {
        &self.0.id
    }

    fn driver(&self) -> &ProviderDriverKind {
        &self.0.driver
    }

    fn continuation_key(&self) -> String {
        self.0.instance.continuation_key()
    }

    async fn capabilities(&self) -> Result<ProviderCapabilities, AdapterError> {
        Ok(capabilities().clone())
    }

    /// `turnScopedSelectionTransition`: a turn starts with its own selection.
    async fn plan_selection_transition(
        &self,
        _current: &ModelSelection,
        _target: &ModelSelection,
        _session: &ProviderCapabilities,
    ) -> Result<SelectionTransition, AdapterError> {
        Ok(SelectionTransition::ApplyOnNextTurn)
    }

    async fn open_session(&self, input: OpenSession) -> Result<OpenAdapterSession, AdapterError> {
        session::open(Arc::clone(&self.0), &input).await
    }
}
