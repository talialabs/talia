//! The driver as the server sees it: `ClaudeDriver.ts` and `makeClaudeAdapter`.

use std::sync::{Arc, OnceLock};

use async_trait::async_trait;
use serde_json::Value;
use talia_kernel::{Cause, DriverFactory};
use talia_model::*;
use talia_provider::{
    AdapterError, OpenAdapterSession, OpenSession, ProviderAdapter, SelectionTransition,
};

use crate::catalog::Catalog;
use crate::host::Host;
use crate::session;
use crate::settings::{Instance, parse_instance};

pub(crate) const DRIVER: &str = "claudeAgent";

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

/// `ClaudeProviderCapabilities`.
pub fn capabilities() -> &'static ProviderCapabilities {
    static CAPABILITIES: OnceLock<ProviderCapabilities> = OnceLock::new();
    CAPABILITIES.get_or_init(|| {
        serde_json::from_str(include_str!("../data/capabilities.json"))
            .expect("the embedded capabilities are generated and tested")
    })
}

pub struct ClaudeFactory {
    host: Host,
}

impl ClaudeFactory {
    pub fn new(host: Host) -> Self {
        Self { host }
    }
}

impl DriverFactory for ClaudeFactory {
    fn driver(&self) -> &'static str {
        DRIVER
    }

    /// Reads Claude's settings files once, for the entrypoint they may set.
    fn adapter(
        &self,
        instance: &ProviderInstanceId,
        config: &Value,
    ) -> Result<Arc<dyn ProviderAdapter>, Cause> {
        let (settings, variables) = parse_instance(config).map_err(talia_kernel::cause)?;
        let catalog = Catalog::bundled().with_custom_models(&settings.custom_models);
        let places = self.host.places.clone();
        let home = Instance::new(settings, &variables, &self.host.process_env, places);
        Ok(Arc::new(ClaudeAdapter(Arc::new(Adapter {
            id: instance.clone(),
            driver: driver(),
            continuation_key: home.continuation_key(),
            instance: Arc::new(home),
            catalog: Arc::new(catalog),
            host: self.host.clone(),
        }))))
    }
}

/// What all sessions of an instance share.
pub(crate) struct Adapter {
    pub id: ProviderInstanceId,
    pub driver: ProviderDriverKind,
    pub continuation_key: String,
    pub instance: Arc<Instance>,
    pub catalog: Arc<Catalog>,
    pub host: Host,
}

struct ClaudeAdapter(Arc<Adapter>);

#[async_trait]
impl ProviderAdapter for ClaudeAdapter {
    fn instance_id(&self) -> &ProviderInstanceId {
        &self.0.id
    }

    fn driver(&self) -> &ProviderDriverKind {
        &self.0.driver
    }

    fn continuation_key(&self) -> String {
        self.0.continuation_key.clone()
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
        session::open(Arc::clone(&self.0), &input)
    }
}
