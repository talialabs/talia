//! The driver as the server sees it (`driver.ts`): one set of settings per
//! instance, with the server its checks share.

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

use crate::client::Http;
use crate::host::Host;
use crate::ledger::Ledger;
use crate::owner::Owner;
use crate::process::Env;
use crate::server::Launch;
use crate::settings::{Settings, parse_instance};
use crate::status::Status;

pub(crate) const DRIVER: &str = "opencode";

pub(crate) fn driver() -> ProviderDriverKind {
    ProviderDriverKind::try_from(DRIVER.to_owned()).expect("the name is not blank")
}

/// `OpenCodeProviderCapabilities`.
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
    /// What its `opencode` runs with.
    pub env: Env,
    pub host: Host,
    pub http: Http,
    pub owner: Owner,
}

/// The instances built so far, by id, each with the settings it was built from.
type Built = HashMap<ProviderInstanceId, (Value, Arc<Instance>)>;

pub struct OpenCodeFactory {
    host: Host,
    http: Http,
    ledger: Arc<Ledger>,
    built: Mutex<Built>,
}

impl OpenCodeFactory {
    pub fn new(host: Host) -> Self {
        let ledger = Arc::new(Ledger::new(&host.state_dir, Arc::clone(&host.env.clock)));
        Self {
            host,
            http: Http::default(),
            ledger,
            built: Mutex::default(),
        }
    }

    fn instance(&self, id: &ProviderInstanceId, config: &Value) -> Result<Arc<Instance>, Cause> {
        let mut built = self.built.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((of, instance)) = built.get(id)
            && of == config
        {
            return Ok(Arc::clone(instance));
        }
        let (mut settings, variables) = parse_instance(config).map_err(talia_kernel::cause)?;
        let host = &self.host;
        settings.binary_path = expand_home(&settings.binary_path, &host.home);
        let env = agent_env(&host.process_env, &[], &variables, &host.home);
        let owner = Owner::new(Launch {
            program: settings.binary_path.clone(),
            env: env.clone(),
            password: settings.server_password.clone(),
            http: self.http.clone(),
            clock: Arc::clone(&host.env.clock),
            ledger: Arc::clone(&self.ledger),
            scopes: host.scopes.clone(),
        });
        let instance = Arc::new(Instance {
            id: id.clone(),
            driver: driver(),
            settings,
            env,
            host: host.clone(),
            http: self.http.clone(),
            owner,
        });
        let replaced = built.insert(id.clone(), (config.clone(), Arc::clone(&instance)));
        // Its server still has the old settings.
        if let Some((_, old)) = replaced
            && let Ok(runtime) = tokio::runtime::Handle::try_current()
        {
            runtime.spawn(async move { old.owner.shut_down().await });
        }
        Ok(instance)
    }

    /// The writer of texts knows a built-in instance only as `null`: that one
    /// is used as it was last built.
    pub(crate) fn writing_instance(
        &self,
        id: &ProviderInstanceId,
        config: &Value,
    ) -> Result<Arc<Instance>, Cause> {
        if config.is_null() {
            let built = self.built.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some((_, instance)) = built.get(id) {
                return Ok(Arc::clone(instance));
            }
        }
        self.instance(id, config)
    }

    /// Stops the servers a talia that is gone left behind.
    pub async fn reap(&self) {
        self.ledger.reap().await;
    }

    /// Ends the servers that checks and titles started.
    pub async fn shut_down(&self) {
        let owners: Vec<Owner> = {
            let built = self.built.lock().unwrap_or_else(PoisonError::into_inner);
            built.values().map(|(_, it)| it.owner.clone()).collect()
        };
        for owner in owners {
            owner.shut_down().await;
        }
    }
}

impl DriverFactory for OpenCodeFactory {
    fn driver(&self) -> &'static str {
        DRIVER
    }

    fn adapter(
        &self,
        instance: &ProviderInstanceId,
        config: &Value,
    ) -> Result<Arc<dyn ProviderAdapter>, Cause> {
        Ok(Arc::new(OpenCodeAdapter(self.instance(instance, config)?)))
    }

    fn status(
        &self,
        instance: &ProviderInstanceId,
        config: &Value,
    ) -> Result<Option<Arc<dyn ProviderStatus>>, Cause> {
        Ok(Some(Arc::new(Status(self.instance(instance, config)?))))
    }
}

pub(crate) struct OpenCodeAdapter(pub Arc<Instance>);

#[async_trait]
impl ProviderAdapter for OpenCodeAdapter {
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
