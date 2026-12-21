use std::collections::HashMap;
use std::sync::Arc;

use talia_app::Registry;

use crate::decide::CommandHandler;
use crate::effect::{EffectHandler, EffectRequest};
use crate::reactor::Reactor;

/// Command type to handler. Filled by the `talia-cmd-*` crates, read by the
/// engine through `needs::<CommandTable>()`.
#[derive(Clone, Default)]
pub struct CommandTable(HashMap<&'static str, Arc<dyn CommandHandler>>);

impl CommandTable {
    pub fn get(&self, kind: &str) -> Option<&Arc<dyn CommandHandler>> {
        self.0.get(kind)
    }
    pub fn insert(&mut self, kind: &'static str, handler: Arc<dyn CommandHandler>) {
        self.0.insert(kind, handler);
    }
}

#[derive(Clone, Default)]
pub struct EffectTable(HashMap<&'static str, Arc<dyn EffectHandler>>);

impl EffectTable {
    pub fn get(&self, kind: &str) -> Option<&Arc<dyn EffectHandler>> {
        self.0.get(kind)
    }
    pub fn insert(&mut self, kind: &'static str, handler: Arc<dyn EffectHandler>) {
        self.0.insert(kind, handler);
    }
}

#[derive(Clone, Default)]
pub struct ReactorList(pub Vec<Arc<dyn Reactor>>);

/// What the orchestration crates add to a feature's `register`.
pub trait OrchestrationRegistry {
    fn command(&mut self, kind: &'static str, handler: Arc<dyn CommandHandler>);
    /// # Panics
    ///
    /// If `kind` is not an effect type.
    fn effect(&mut self, kind: &'static str, handler: Arc<dyn EffectHandler>);
    fn reactor(&mut self, reactor: Arc<dyn Reactor>);
}

impl OrchestrationRegistry for Registry {
    fn command(&mut self, kind: &'static str, handler: Arc<dyn CommandHandler>) {
        if self.claim_in_slot(format!("command {kind}")) {
            self.slot::<CommandTable>().insert(kind, handler);
        }
    }

    fn effect(&mut self, kind: &'static str, handler: Arc<dyn EffectHandler>) {
        assert!(
            EffectRequest::types().any(|known| known == kind),
            "{kind} is not an effect type"
        );
        if self.claim_in_slot(format!("effect {kind}")) {
            self.slot::<EffectTable>().insert(kind, handler);
        }
    }

    fn reactor(&mut self, reactor: Arc<dyn Reactor>) {
        self.slot::<ReactorList>().0.push(reactor);
    }
}
