//! The driver as the server sees it (`driver.ts`): one set of settings per
//! instance.

use std::sync::{Arc, OnceLock};

use async_trait::async_trait;
use serde_json::Value;
use talia_claude::launch::expand_home;
use talia_claude::settings::agent_env;
use talia_kernel::{Cause, DriverFactory, ProviderStatus};
use talia_model::*;
use talia_provider::{
    AdapterError, OpenAdapterSession, OpenSession, ProviderAdapter, SelectionTransition,
};

use crate::host::Host;
use crate::launch::Env;
use crate::settings::{Settings, parse_instance};
use crate::status::Status;

pub(crate) const DRIVER: &str = "pi";

pub(crate) fn driver() -> ProviderDriverKind {
    ProviderDriverKind::try_from(DRIVER.to_owned()).expect("the name is not blank")
}

/// `PiProviderCapabilities`.
pub fn capabilities() -> &'static ProviderCapabilities {
    static CAPABILITIES: OnceLock<ProviderCapabilities> = OnceLock::new();
    CAPABILITIES.get_or_init(|| {
        serde_json::from_str(include_str!("../data/capabilities.json"))
            .expect("the embedded capabilities are generated and tested")
    })
}

/// What all that belongs to an instance shares.
pub(crate) struct Instance {
    pub id: ProviderInstanceId,
    pub driver: ProviderDriverKind,
    pub settings: Settings,
    /// What its `pi` runs with.
    pub env: Env,
    pub host: Host,
}

pub struct PiFactory {
    host: Host,
}

impl PiFactory {
    pub fn new(host: Host) -> Self {
        Self { host }
    }

    pub(crate) fn instance(
        &self,
        id: &ProviderInstanceId,
        config: &Value,
    ) -> Result<Arc<Instance>, Cause> {
        let (mut settings, variables) = parse_instance(config).map_err(talia_kernel::cause)?;
        let host = &self.host;
        settings.binary_path = expand_home(&settings.binary_path, &host.home);
        let env = agent_env(&host.process_env, &[], &variables, &host.home);
        Ok(Arc::new(Instance {
            id: id.clone(),
            driver: driver(),
            settings,
            env,
            host: host.clone(),
        }))
    }
}

impl DriverFactory for PiFactory {
    fn driver(&self) -> &'static str {
        DRIVER
    }

    fn adapter(
        &self,
        instance: &ProviderInstanceId,
        config: &Value,
    ) -> Result<Arc<dyn ProviderAdapter>, Cause> {
        Ok(Arc::new(PiAdapter(self.instance(instance, config)?)))
    }

    fn status(
        &self,
        instance: &ProviderInstanceId,
        config: &Value,
    ) -> Result<Option<Arc<dyn ProviderStatus>>, Cause> {
        Ok(Some(Arc::new(Status(self.instance(instance, config)?))))
    }
}

pub(crate) struct PiAdapter(pub Arc<Instance>);

#[async_trait]
impl ProviderAdapter for PiAdapter {
    fn instance_id(&self) -> &ProviderInstanceId {
        &self.0.id
    }

    fn driver(&self) -> &ProviderDriverKind {
        &self.0.driver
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
        crate::session::open(Arc::clone(&self.0), input).await
    }
}
