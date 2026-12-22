//! A conversation that goes on elsewhere: on another provider instance, which
//! is told what happened so far when it cannot read the native conversation.
//! See `docs/design/as-built/talia-cmd-fork.md`.
//!
//! The decisions that start turns (`talia-cmd-message`, `talia-cmd-queue`) ask
//! for these parts through [`ContextHandoffs`].

use std::sync::Arc;

use async_trait::async_trait;
use talia_app::{Feature, Registry, Want};
use talia_kernel::{
    Cause, ContextHandoffs, Env, HandoffError, ImportedHistory, ReadError, Reads, RestartHistory,
    SwitchHandoff, SwitchHandoffs, SwitchHistory, SwitchPlan,
};
use talia_model::*;
use talia_provider::AdapterCatalog;

mod history;
mod switch;

/// Implements [`ContextHandoffs`].
pub struct Handoffs {
    /// Without it no instance is available.
    pub adapters: Want<dyn AdapterCatalog>,
}

#[async_trait]
impl ContextHandoffs for Handoffs {
    async fn plan_switch(
        &self,
        records: &ThreadRecords,
        current: &ModelSelection,
        target: &ModelSelection,
    ) -> Result<SwitchPlan, Cause> {
        switch::plan(&self.adapters, records, current, target).await
    }

    async fn switch_history(
        &self,
        reads: &Arc<dyn Reads>,
        env: &Env,
        input: SwitchHistory<'_>,
    ) -> Result<SwitchHandoffs, HandoffError> {
        history::switch(reads, env, input).await
    }

    async fn restart_history(
        &self,
        reads: &Arc<dyn Reads>,
        env: &Env,
        input: RestartHistory<'_>,
    ) -> Result<SwitchHandoff, HandoffError> {
        history::restart(reads, env, input).await
    }

    async fn imported_history(
        &self,
        reads: &Arc<dyn Reads>,
        env: &Env,
        input: ImportedHistory<'_>,
    ) -> Result<Option<ContextHandoff>, HandoffError> {
        let items = history::imported_items(reads, input.thread, input.boundary).await?;
        Ok(history::imported(env, &input.run, &input.thread.id, &items))
    }

    async fn inherited_items(
        &self,
        reads: &Arc<dyn Reads>,
        thread: &Thread,
    ) -> Result<Vec<TurnItem>, ReadError> {
        history::inherited(reads, thread).await
    }
}

pub struct CmdFork;

impl Feature for CmdFork {
    fn name(&self) -> &'static str {
        "cmd-fork"
    }

    fn register(&self, app: &mut Registry) {
        let adapters = app.wants::<dyn AdapterCatalog>();
        app.provides::<dyn ContextHandoffs>(Arc::new(Handoffs { adapters }));
    }
}
