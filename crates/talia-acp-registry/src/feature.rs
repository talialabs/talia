//! Puts the driver into the server's list.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_acp::session::{AcpAdapter, Host, Instance as Adapter};
use talia_agent_scope::AgentScopes;
use talia_app::{Feature, Need, Registry as App, ServerOptions, Want};
use talia_claude_cli::process_env;
use talia_kernel::{
    Cause, DriverFactory, DriverList, Env, ProviderSnapshots, ProviderStatus, TextGenerator,
};
use talia_model::*;
use talia_prims::SystemRandom;
use talia_provider::{
    AdapterError, Continuations, McpSessions, OpenAdapterSession, OpenSession, ProviderAdapter,
    SelectionTransition,
};

use crate::accounts::{self, Accounts, Record};
use crate::agents::Shared;
use crate::flavor::{DRIVER, Registry};
use crate::rpc;
use crate::sessions;
use crate::settings::Instance;
use crate::status::{Cache, Status};
use crate::text::Writer;

const NO_SWITCH: &str = "The active ACP session does not expose a model-switch capability.";

/// Adds agents that a person added, over ACP, to the [`DriverList`].
pub struct AcpRegistryFeature;

impl Feature for AcpRegistryFeature {
    fn name(&self) -> &'static str {
        DRIVER
    }

    fn register(&self, app: &mut App) {
        let snapshots = app.wants::<dyn ProviderSnapshots>();
        let shared = Shared::new(app.needs::<Env>(), app.needs::<ServerOptions>(), snapshots);
        rpc::register(app, &shared);
        let caches = Caches::default();
        sessions::register(app, &shared, &caches);
        let accounts = Accounts {
            agents: Arc::clone(&shared),
            env: app.needs::<Env>(),
            options: app.needs::<ServerOptions>(),
            caches: Arc::clone(&caches),
        };
        app.provides::<Accounts>(Arc::new(accounts));
        talia_acp::remember_program();
        let driver = Driver {
            env: app.needs::<Env>(),
            options: app.needs::<ServerOptions>(),
            mcp: app.wants::<McpSessions>(),
            continuations: app.wants::<Continuations>(),
            scopes: app.wants::<AgentScopes>(),
            snapshots: app.wants::<dyn ProviderSnapshots>(),
            host: OnceLock::new(),
            caches,
            agents: shared,
        };
        app.slot::<DriverList>().0.push(Arc::new(driver));
    }
}

/// What earlier checks found, by instance and by how its agent is started.
pub(crate) type Caches = Arc<Mutex<HashMap<(String, String), Arc<Mutex<Cache>>>>>;

struct Driver {
    env: Need<Env>,
    options: Need<ServerOptions>,
    mcp: Want<McpSessions>,
    continuations: Want<Continuations>,
    scopes: Want<AgentScopes>,
    snapshots: Want<dyn ProviderSnapshots>,
    host: OnceLock<Host>,
    caches: Caches,
    agents: Arc<Shared>,
}

impl Driver {
    fn host(&self) -> &Host {
        self.host.get_or_init(|| Host {
            env: (**self.env.get()).clone(),
            random: Arc::new(SystemRandom),
            spawner: Arc::new(self.agents.spawner(Arc::clone(&self.env.get().uuids))),
            attachments_dir: self.options.get().state_dir.join("attachments"),
            mcp: self.mcp.get().cloned().unwrap_or_default(),
            continuations: self.continuations.get().cloned().unwrap_or_default(),
            scopes: AgentScopes::of(&self.scopes),
        })
    }

    /// What an instance's list entry and its sessions share.
    fn cache(&self, instance: &ProviderInstanceId, own: &Instance) -> Arc<Mutex<Cache>> {
        // What a changed command said no longer counts. Hashed, as the
        // environment holds the secrets the instance names.
        let started = accounts::hex(&json!(format!(
            "{:?}\0{}\0{:?}\0{}\0{:?}",
            own.source, own.command_path, own.command_args, own.auth_method_id, own.env
        )));
        let mut caches = self.caches.lock().unwrap_or_else(PoisonError::into_inner);
        let id = instance.to_string();
        caches.retain(|(other, how), _| *other != id || *how == started);
        let record = self.record(&id, own);
        let kept = caches.entry((id, started));
        Arc::clone(kept.or_insert_with(|| Arc::new(Mutex::new(Cache::of(record)))))
    }

    fn record(&self, id: &str, own: &Instance) -> Record {
        Record::new(&self.options.get().base_dir, id, own)
    }
}

/// An instance's entry in the settings, over the server's own environment.
pub(crate) fn read(config: &Value) -> Result<Arc<Instance>, Cause> {
    let home = std::env::home_dir().unwrap_or_default();
    let instance = Instance::read(config, &process_env(), &home).map_err(talia_kernel::cause)?;
    Ok(Arc::new(instance))
}

impl DriverFactory for Driver {
    fn driver(&self) -> &'static str {
        DRIVER
    }

    fn adapter(
        &self,
        instance: &ProviderInstanceId,
        config: &Value,
    ) -> Result<Arc<dyn ProviderAdapter>, Cause> {
        let own = read(config)?;
        let flavor = Registry {
            agents: Arc::clone(&self.agents),
            id: instance.clone(),
            cache: self.cache(instance, &own),
            instance: own,
            snapshots: self.snapshots.clone(),
            clock: Arc::clone(&self.host().env.clock),
            hermes: Default::default(),
            devin: Default::default(),
        };
        let host = self.host().clone();
        let adapter = AcpAdapter::new(instance.clone(), Arc::new(flavor), host);
        Ok(Arc::new(Turns(Adapter(adapter))))
    }

    fn status(
        &self,
        instance: &ProviderInstanceId,
        config: &Value,
    ) -> Result<Option<Arc<dyn ProviderStatus>>, Cause> {
        let own = read(config)?;
        let cache = self.cache(instance, &own);
        let record = self.record(instance.as_str(), &own);
        let host = self.host();
        Ok(Some(Arc::new(Status {
            record,
            agents: Arc::clone(&self.agents),
            id: instance.to_string(),
            instance: own,
            cwd: self.options.get().cwd.clone(),
            spawner: Arc::clone(&host.spawner),
            clock: Arc::clone(&host.env.clock),
            cache,
        })))
    }

    fn text_generator(&self) -> Option<Arc<dyn TextGenerator>> {
        let host = self.host();
        Some(Arc::new(Writer {
            agents: Arc::clone(&self.agents),
            spawner: Arc::clone(&host.spawner),
            clock: Arc::clone(&host.env.clock),
        }))
    }
}

/// The adapter, except for what a turn with another model does: a session that
/// cannot switch refuses it rather than starting anew
/// (`acpSelectionTransition`).
struct Turns(Adapter);

#[async_trait]
impl ProviderAdapter for Turns {
    fn instance_id(&self) -> &ProviderInstanceId {
        self.0.instance_id()
    }

    fn driver(&self) -> &ProviderDriverKind {
        self.0.driver()
    }

    fn continuation_key(&self) -> String {
        self.0.continuation_key()
    }

    async fn capabilities(&self) -> Result<ProviderCapabilities, AdapterError> {
        self.0.capabilities().await
    }

    async fn plan_selection_transition(
        &self,
        current: &ModelSelection,
        target: &ModelSelection,
        session: &ProviderCapabilities,
    ) -> Result<SelectionTransition, AdapterError> {
        let switches = session.sessions.supports_model_switch_in_session;
        Ok(if current.model != target.model && !switches {
            SelectionTransition::Reject {
                reason: NO_SWITCH.to_owned(),
            }
        } else {
            SelectionTransition::ApplyOnNextTurn
        })
    }

    async fn needs_own_turn(&self, text: &str, thread: &ProviderThreadId) -> bool {
        self.0.needs_own_turn(text, thread).await
    }

    async fn open_session(&self, input: OpenSession) -> Result<OpenAdapterSession, AdapterError> {
        self.0.open_session(input).await
    }
}
