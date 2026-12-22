//! The driver as the server sees it (`driver.ts`): one set of settings per
//! instance.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use async_trait::async_trait;
use serde_json::Value;
use talia_claude::launch::expand_home;
use talia_claude::settings::agent_env;
use talia_kernel::{Cause, DriverFactory, ProviderStatus};
use talia_model::*;
use talia_provider::{
    AdapterError, OpenAdapterSession, OpenSession, ProviderAdapter, SelectionTransition,
};

use crate::host::{Env, Host};
use crate::serve;
use crate::settings::{Settings, parse_instance};
use crate::status::Status;
use crate::usage::Latest;

pub(crate) const DRIVER: &str = "muse";

pub(crate) fn driver() -> ProviderDriverKind {
    ProviderDriverKind::try_from(DRIVER.to_owned()).expect("the name is not blank")
}

/// `MuseProviderCapabilities`.
pub fn capabilities() -> &'static ProviderCapabilities {
    static CAPABILITIES: OnceLock<ProviderCapabilities> = OnceLock::new();
    CAPABILITIES.get_or_init(|| {
        serde_json::from_str(include_str!("../data/capabilities.json"))
            .expect("the embedded capabilities are generated and tested")
    })
}

/// The models the last check of an instance found, which its turns need.
pub(crate) type Catalog = Arc<Mutex<Vec<Value>>>;

/// What all that belongs to an instance shares.
pub(crate) struct Instance {
    pub id: ProviderInstanceId,
    pub driver: ProviderDriverKind,
    pub settings: Settings,
    /// What its `muse` runs with.
    pub env: Env,
    pub host: Host,
    pub catalog: Catalog,
    pub usage: Latest,
}

impl Instance {
    pub fn models(&self) -> Vec<Value> {
        self.catalog
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

pub struct MuseFactory {
    host: Host,
    seen: Mutex<HashMap<ProviderInstanceId, (Catalog, Latest)>>,
}

impl MuseFactory {
    pub fn new(host: Host) -> Self {
        Self {
            host,
            seen: Mutex::default(),
        }
    }

    pub(crate) fn instance(
        &self,
        id: &ProviderInstanceId,
        config: &Value,
    ) -> Result<Arc<Instance>, Cause> {
        let (mut settings, variables) = parse_instance(config).map_err(talia_kernel::cause)?;
        let host = &self.host;
        settings.binary_path = expand_home(&settings.binary_path, &host.home);
        let inherited = serve::environment(&host.process_env);
        let env = agent_env(&inherited, &[], &variables, &host.home);
        let (catalog, usage) = self
            .seen
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(id.clone())
            .or_default()
            .clone();
        Ok(Arc::new(Instance {
            id: id.clone(),
            driver: driver(),
            settings,
            env,
            host: host.clone(),
            catalog,
            usage,
        }))
    }
}

impl DriverFactory for MuseFactory {
    fn driver(&self) -> &'static str {
        DRIVER
    }

    fn adapter(
        &self,
        instance: &ProviderInstanceId,
        config: &Value,
    ) -> Result<Arc<dyn ProviderAdapter>, Cause> {
        Ok(Arc::new(MuseAdapter(self.instance(instance, config)?)))
    }

    fn status(
        &self,
        instance: &ProviderInstanceId,
        config: &Value,
    ) -> Result<Option<Arc<dyn ProviderStatus>>, Cause> {
        Ok(Some(Arc::new(Status(self.instance(instance, config)?))))
    }
}

pub(crate) struct MuseAdapter(pub Arc<Instance>);

#[async_trait]
impl ProviderAdapter for MuseAdapter {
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
