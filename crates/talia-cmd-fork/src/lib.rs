//! A conversation that goes on elsewhere: on another provider instance, which
//! is told what happened so far when it cannot read the native conversation.
//! See `docs/design/as-built/talia-cmd-fork.md`.
//!
//! [`Forks`] decides `thread.fork`, `thread.merge_back`, `provider-session.detach`
//! and `thread.project.adopt-folder`. The decisions that start turns
//! (`talia-cmd-message`, `talia-cmd-queue`) ask for what the next agent is told
//! through [`ContextHandoffs`].

use std::sync::Arc;

use async_trait::async_trait;
use talia_app::{Feature, Registry, Want};
use talia_kernel::{
    Cause, CommandHandler, ContextHandoffs, Decide, DispatchError, Env, ForkHandoffs, ForkHistory,
    ForkPlan, ForkStart, HandoffError, ImportedHistory, MergeHandoff, MergeHistory,
    OrchestrationRegistry, Outbox, ProjectFolders, ReadError, Reads, RestartHistory,
    SettingsReader, SwitchHandoff, SwitchHandoffs, SwitchHistory, SwitchPlan, WorkspaceHolds,
};
use talia_model::*;
use talia_provider::AdapterCatalog;

mod capture;
mod fork;
mod helpers;
mod history;
mod merge;
mod place;
mod start;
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

    async fn fork_items(
        &self,
        reads: &Arc<dyn Reads>,
        source: &ThreadRecords,
        run: &Run,
        fork: &ThreadId,
    ) -> Result<Vec<TurnItem>, ReadError> {
        start::fork_items(reads, source, run, fork).await
    }

    async fn plan_fork(
        &self,
        reads: &Arc<dyn Reads>,
        input: ForkStart<'_>,
    ) -> Result<ForkPlan, HandoffError> {
        start::plan(reads, input).await
    }

    async fn fork_history(
        &self,
        reads: &Arc<dyn Reads>,
        env: &Env,
        input: ForkHistory<'_>,
    ) -> Result<ForkHandoffs, HandoffError> {
        start::fork_history(reads, env, input).await
    }

    async fn merge_history(
        &self,
        reads: &Arc<dyn Reads>,
        env: &Env,
        input: MergeHistory<'_>,
    ) -> Result<MergeHandoff, HandoffError> {
        start::merge_history(reads, env, input).await
    }
}

/// What the commands ask other crates for.
#[derive(Clone)]
pub struct Services {
    /// Without it no fork joins a thread group.
    pub settings: Want<dyn SettingsReader>,
    /// Without it no worktree is being prepared.
    pub holds: Want<dyn WorkspaceHolds>,
    /// Without it a fork right after a turn does not wait for its checkpoint.
    pub outbox: Want<dyn Outbox>,
    /// Without it no project exists.
    pub folders: Want<dyn ProjectFolders>,
}

/// The handler of [`Forks::COMMANDS`].
pub struct Forks {
    services: Services,
}

impl Forks {
    pub const COMMANDS: [&str; 4] = [
        "thread.fork",
        "thread.merge_back",
        "provider-session.detach",
        "thread.project.adopt-folder",
    ];

    #[must_use]
    pub fn new(services: Services) -> Self {
        Self { services }
    }
}

#[async_trait]
impl CommandHandler for Forks {
    async fn decide(&self, cx: &mut Decide<'_>, command: &Command) -> Result<(), DispatchError> {
        match command {
            Command::Client(client) => match client.as_ref() {
                ClientCommand::ThreadFork(fork) => {
                    fork::fork(&self.services, cx, command, fork).await
                }
                ClientCommand::ThreadMergeBack(merge) => {
                    merge::merge_back(cx, command, merge).await
                }
                ClientCommand::ProviderSessionDetach(detach) => {
                    place::detach(cx, command, detach).await
                }
                _ => Err(helpers::unbuilt(cx, command)),
            },
            Command::Internal(internal) => match internal.as_ref() {
                InternalCommand::ThreadProjectAdoptFolder { project_id, .. } => {
                    place::adopt_folder(&self.services, cx, command, project_id).await
                }
                _ => Err(helpers::unbuilt(cx, command)),
            },
            Command::InterruptEvenIfSettled(_) => Err(helpers::unbuilt(cx, command)),
        }
    }

    async fn before_locks(
        &self,
        reads: &dyn Reads,
        command: &Command,
    ) -> Result<(), DispatchError> {
        capture::awaited(&self.services, reads, command).await;
        Ok(())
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
        let forks = Arc::new(Forks::new(Services {
            settings: app.wants::<dyn SettingsReader>(),
            holds: app.wants::<dyn WorkspaceHolds>(),
            outbox: app.wants::<dyn Outbox>(),
            folders: app.wants::<dyn ProjectFolders>(),
        }));
        for command in Forks::COMMANDS {
            app.command(command, forks.clone());
        }
    }
}
