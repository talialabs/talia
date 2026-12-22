//! What the other crates of a server provide: the case's agents, and the folder
//! its threads work in.

use std::sync::Arc;

use async_trait::async_trait;
use serde_json::Value;
use talia_kernel::testing::{FakeSession, id};
use talia_kernel::{Cause, PolicyResolver, ReleaseReason, SessionError, Sessions, TurnHold};
use talia_model::*;
use talia_provider::{
    AdapterCatalog, AdapterError, AdapterEvents, OpenAdapterSession, OpenSession, ProviderAdapter,
    RuntimePolicy, SelectionTransition, SessionRuntime,
};

struct Agent {
    instance: ProviderInstanceId,
    driver: ProviderDriverKind,
    capabilities: ProviderCapabilities,
}

#[async_trait]
impl ProviderAdapter for Agent {
    fn instance_id(&self) -> &ProviderInstanceId {
        &self.instance
    }
    fn driver(&self) -> &ProviderDriverKind {
        &self.driver
    }
    async fn capabilities(&self) -> Result<ProviderCapabilities, AdapterError> {
        Ok(self.capabilities.clone())
    }
    async fn plan_selection_transition(
        &self,
        _current: &ModelSelection,
        _target: &ModelSelection,
        _session: &ProviderCapabilities,
    ) -> Result<SelectionTransition, AdapterError> {
        Ok(SelectionTransition::ApplyOnNextTurn)
    }
    async fn open_session(&self, _input: OpenSession) -> Result<OpenAdapterSession, AdapterError> {
        panic!("no session is opened here")
    }
}

pub struct Agents(Vec<Arc<Agent>>);

impl Agents {
    pub fn of(answer: &Value) -> Self {
        let agents = answer["providers"].as_object().unwrap().iter();
        let agents = agents.map(|(instance, agent)| {
            Arc::new(Agent {
                instance: id(instance),
                driver: id(agent["driver"].as_str().unwrap()),
                capabilities: serde_json::from_value(agent["capabilities"].clone()).unwrap(),
            })
        });
        Self(agents.collect())
    }
}

#[async_trait]
impl AdapterCatalog for Agents {
    async fn get(&self, instance: &ProviderInstanceId) -> Option<Arc<dyn ProviderAdapter>> {
        let found = self.0.iter().find(|agent| agent.instance == *instance);
        found.map(|agent| agent.clone() as Arc<dyn ProviderAdapter>)
    }
    async fn list(&self) -> Vec<ProviderInstanceId> {
        self.0.iter().map(|agent| agent.instance.clone()).collect()
    }
}

pub struct Folder;

#[async_trait]
impl PolicyResolver for Folder {
    async fn resolve(
        &self,
        thread: &Thread,
        _selection: &ModelSelection,
        _include_workspace: bool,
    ) -> Result<RuntimePolicy, Cause> {
        let worktree = thread.worktree_path.as_ref();
        let cwd = worktree.map_or("/workspace", |path| path.as_str());
        Ok(RuntimePolicy {
            runtime_mode: thread.runtime_mode,
            interaction_mode: thread.interaction_mode,
            cwd: Some(cwd.to_owned()),
            approval_policy: None,
            sandbox_policy: None,
            max_runtime_mode: None,
            workspace: None,
            environment: Default::default(),
        })
    }
}

/// The sessions the stored threads run in are alive.
pub struct Alive(Vec<Arc<FakeSession>>);

impl Alive {
    pub fn of(answer: &Value) -> Self {
        let tables = &answer["before"]["tables"];
        let payloads = |table: &str| -> Vec<Value> {
            let rows = tables[format!("orchestration_v2_projection_{table}")].as_array();
            let rows = rows.into_iter().flatten();
            rows.map(|row| serde_json::from_str(row["payload_json"].as_str().unwrap()).unwrap())
                .collect()
        };
        let provider_threads = payloads("provider_threads");
        let sessions = payloads("provider_sessions").into_iter().map(|session| {
            let own = { provider_threads.iter() }
                .find(|thread| thread["providerSessionId"] == session["id"])
                .unwrap_or(&provider_threads[0]);
            let thread = talia_contracts::stored::from_value(own.clone()).unwrap();
            let session = talia_contracts::stored::from_value(session).unwrap();
            Arc::new(FakeSession::new(session, thread).0)
        });
        Self(sessions.collect())
    }
}

#[async_trait]
impl Sessions for Alive {
    async fn open(&self, _input: OpenSession) -> Result<Arc<dyn SessionRuntime>, SessionError> {
        panic!("no session is opened here")
    }
    async fn get(&self, id: &ProviderSessionId) -> Option<Arc<dyn SessionRuntime>> {
        let found = self.0.iter().find(|s| s.provider_session().id == *id);
        found.map(|session| session.clone() as Arc<dyn SessionRuntime>)
    }
    async fn release(
        &self,
        _id: &ProviderSessionId,
        _reason: ReleaseReason,
        _detail: Option<String>,
    ) -> Result<(), SessionError> {
        panic!("no session is released here")
    }
    async fn detach(
        &self,
        _id: &ProviderSessionId,
        _thread_id: &ThreadId,
        _detail: Option<String>,
    ) -> Result<(), SessionError> {
        panic!("no session is detached here")
    }
    async fn hold_for_turn(
        &self,
        _id: &ProviderSessionId,
        _provider_thread_id: &ProviderThreadId,
        _run_ordinal: u64,
    ) -> TurnHold {
        TurnHold(None)
    }
    async fn turn_events(
        &self,
        _id: &ProviderSessionId,
        _provider_thread_ids: &[ProviderThreadId],
    ) -> Result<AdapterEvents, SessionError> {
        panic!("no turn is followed here")
    }
    async fn shutdown(&self) {}
}
