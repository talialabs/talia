//! `message.dispatch` as upstream's caller had it: its own agents, and
//! `/workspace` for every thread.

use std::sync::Arc;

use async_trait::async_trait;
use serde_json::Value;
use talia_app::Want;
use talia_cmd_message::{MessageDispatch, Services};
use talia_kernel::testing::id;
use talia_kernel::{Cause, CommandHandler, PolicyResolver};
use talia_model::*;
use talia_provider::{
    AdapterCatalog, AdapterError, OpenAdapterSession, OpenSession, ProviderAdapter, RuntimePolicy,
    SelectionTransition,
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
        panic!("a new run does not ask")
    }
    async fn open_session(&self, _input: OpenSession) -> Result<OpenAdapterSession, AdapterError> {
        panic!("a decision opens no session")
    }
}

struct Agents(Vec<Arc<Agent>>);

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

struct Folder;

#[async_trait]
impl PolicyResolver for Folder {
    async fn resolve(
        &self,
        thread: &Thread,
        _selection: &ModelSelection,
        _include_workspace: bool,
    ) -> Result<RuntimePolicy, Cause> {
        let worktree = thread.worktree_path.as_ref();
        Ok(RuntimePolicy {
            runtime_mode: thread.runtime_mode,
            interaction_mode: thread.interaction_mode,
            cwd: Some(
                worktree
                    .map_or("/workspace", |path| path.as_str())
                    .to_owned(),
            ),
            approval_policy: None,
            sandbox_policy: None,
            max_runtime_mode: None,
            workspace: None,
            environment: Default::default(),
        })
    }
}

pub fn handler(answer: &Value) -> Arc<dyn CommandHandler> {
    let agents = answer["providers"].as_object().into_iter().flatten();
    // Cases that send no message may name their agent's capabilities only in part.
    let agents = agents.filter_map(|(instance, agent)| {
        let capabilities = serde_json::from_value(agent["capabilities"].clone()).ok()?;
        Some(Arc::new(Agent {
            instance: id(instance),
            driver: id(agent["driver"].as_str()?),
            capabilities,
        }))
    });
    Arc::new(MessageDispatch::new(Services {
        handoffs: Want::absent(),
        adapters: Want::ready(Arc::new(Agents(agents.collect()))),
        policy: Want::ready(Arc::new(Folder)),
        sessions: Want::absent(),
        queue: Want::absent(),
        holds: Want::absent(),
        settings: Want::absent(),
        delegation: Want::absent(),
    }))
}
