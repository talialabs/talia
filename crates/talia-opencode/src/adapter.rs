//! The driver as the server sees it (`driver.ts`): one set of settings per
//! instance, with the server its checks share.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock, PoisonError, Weak};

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
use crate::server::{Generation, Launch};
use crate::settings::{Settings, parse_instance};
use crate::status::Status;
use crate::v2::api::Api;
use crate::{v2, version};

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
    /// The server of OpenCode 1.x that checks and texts share.
    pub owner: Owner,
    /// The one of OpenCode 2, which everything of the instance shares.
    pub v2: v2::server::Server,
    pub loader: v2::catalog::Loader,
    /// What follows the lists of an OpenCode 2.
    pub watch: v2::watch::Watch,
    /// Lives while somebody shows this instance.
    pub held: Mutex<Weak<Held>>,
    /// The version the last check found.
    pub probed: Arc<Mutex<Option<String>>>,
    /// The factory's.
    pub replacing: Replacing,
    /// The version of an OpenCode 2 found to have no route for a workspace's
    /// budgets, which is not asked again.
    pub budgetless: Mutex<Option<String>>,
    pub workspaces: v2::usage::Workspaces,
}

impl Instance {
    /// The version the last check found.
    pub fn probed_version(&self) -> Option<String> {
        let probed = self.probed.lock().unwrap_or_else(PoisonError::into_inner);
        probed.clone()
    }

    fn held(self: &Arc<Self>) -> Arc<Held> {
        let mut held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
        held.upgrade().unwrap_or_else(|| {
            let made = Arc::new(Held(Arc::downgrade(self)));
            *held = Arc::downgrade(&made);
            made
        })
    }

    /// Whether the last check found an OpenCode 2.
    pub fn is_second(&self) -> bool {
        let probed = self.probed.lock().unwrap_or_else(PoisonError::into_inner);
        probed.as_deref().is_some_and(version::is_second_generation)
    }
}

/// Held by each status of an instance. Once nobody shows it, as when it is
/// taken out of the settings, nothing of it is followed any more.
pub(crate) struct Held(Weak<Instance>);

impl Drop for Held {
    fn drop(&mut self) {
        if let Some(instance) = self.0.upgrade() {
            instance.watch.stop();
        }
    }
}

/// The instances built so far, by id, each with the settings it was built from.
type Built = HashMap<ProviderInstanceId, (Value, Arc<Instance>)>;

/// Held while a registered service is replaced, which the end of the server
/// waits for. True once the server ends: then none is replaced any more.
type Replacing = Arc<tokio::sync::Mutex<bool>>;

pub struct OpenCodeFactory {
    host: Host,
    http: Http,
    ledger: Arc<Ledger>,
    built: Mutex<Built>,
    replacing: Replacing,
}

impl OpenCodeFactory {
    pub fn new(host: Host) -> Self {
        let ledger = Arc::new(Ledger::new(&host.state_dir, Arc::clone(&host.env.clock)));
        Self {
            host,
            http: Http::default(),
            ledger,
            built: Mutex::default(),
            replacing: Arc::default(),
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
        let launch = Launch {
            program: settings.binary_path.clone(),
            env: env.clone(),
            password: settings.server_password.clone(),
            http: self.http.clone(),
            clock: Arc::clone(&host.env.clock),
            ledger: Arc::clone(&self.ledger),
            scopes: host.scopes.clone(),
            generation: Generation::First,
        };
        let probed = Arc::new(Mutex::new(None::<String>));
        let v2 = if settings.server_url.is_empty() {
            let precompute_off = {
                let probed = Arc::clone(&probed);
                let switch = Arc::clone(&host.background_compaction);
                Arc::new(move || {
                    let version = probed.lock().unwrap_or_else(PoisonError::into_inner);
                    version.as_deref().is_some_and(version::precomputes) && !switch()
                })
            };
            v2::server::Kind::Owned(Owner::new(Launch {
                generation: Generation::Second { precompute_off },
                password: String::new(),
                ..launch.clone()
            }))
        } else {
            let clock = Arc::clone(&host.env.clock);
            v2::server::Kind::Configured {
                api: Api::new(
                    self.http.clone(),
                    &settings.server_url,
                    &settings.server_password,
                    clock,
                ),
                verified: Default::default(),
            }
        };
        let v2 = v2::server::Server::new(v2);
        let owner = Owner::new(launch);
        let instance = Arc::new(Instance {
            id: id.clone(),
            driver: driver(),
            settings,
            env,
            host: host.clone(),
            http: self.http.clone(),
            owner,
            v2,
            budgetless: Mutex::default(),
            workspaces: Default::default(),
            loader: Default::default(),
            watch: Default::default(),
            held: Mutex::default(),
            probed,
            replacing: Arc::clone(&self.replacing),
        });
        let followed = Arc::downgrade(&instance);
        instance.v2.on_verified(move |api, external| {
            if let Some(instance) = followed.upgrade() {
                v2::watch::connected(instance, api.clone(), external);
            }
        });
        let replaced = built.insert(id.clone(), (config.clone(), Arc::clone(&instance)));
        // Its server still has the old settings, and nothing of it is followed.
        if let Some((_, old)) = replaced {
            old.watch.close();
            if let Ok(runtime) = tokio::runtime::Handle::try_current() {
                runtime.spawn(async move {
                    old.owner.shut_down().await;
                    old.v2.shut_down().await;
                });
            }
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
        *self.replacing.lock().await = true;
        let instances: Vec<Arc<Instance>> = {
            let built = self.built.lock().unwrap_or_else(PoisonError::into_inner);
            built.values().map(|(_, it)| Arc::clone(it)).collect()
        };
        for instance in instances {
            instance.watch.close();
            instance.owner.shut_down().await;
            instance.v2.shut_down().await;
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
        let instance = self.instance(instance, config)?;
        let held = instance.held();
        Ok(Some(Arc::new(Status(instance, held))))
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
        if self.0.is_second() {
            let probed = self.0.probed_version().unwrap_or_default();
            return Ok(v2::session::capabilities(&probed));
        }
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
        // Which protocol to speak is the version's to say.
        if self.0.probed_version().is_none() {
            self.0.probe().await;
        }
        if self.0.is_second() {
            return v2::session::open(Arc::clone(&self.0), input).await;
        }
        crate::session::open(Arc::clone(&self.0), input).await
    }
}
