//! `message.dispatch`: upstream's `dispatchMessage` (`Orchestrator.ts:8550-11573`)
//! and the guards of its command case.
//!
//! A message to an idle thread starts a run. One sent while a run is active
//! joins its turn, restarts it or waits in the queue. What is left out refuses
//! with a sentence that says so: plans and the server's own wakes. See
//! `docs/design/as-built/talia-cmd-message.md`.

use std::sync::Arc;

use async_trait::async_trait;
use talia_app::{EnvironmentCapabilities, Feature, Registry, Want};
use talia_kernel::{
    CommandHandler, ContextHandoffs, Decide, DelegationHooks, DispatchError, OrchestrationRegistry,
    Place, PolicyResolver, QueueControl, Reads, Sessions, SettingsReader, WorkspaceHolds,
};
use talia_model::{ClientCommand, Command, InternalCommand};
use talia_provider::AdapterCatalog;

mod ask;
mod dispatch;
mod goals;
mod guards;
mod limit;
mod moved;
mod output;
mod queue;
mod queued;
mod records;
mod refuse;
mod start;
mod steer;
mod worktree;

pub use queued::QueuedMessages;

/// What a message asks other crates for.
#[derive(Clone)]
pub struct Services {
    /// Without it no message can be sent: every run names its agent.
    pub adapters: Want<dyn AdapterCatalog>,
    /// Without it no message can be sent: the run's folder comes from here.
    pub policy: Want<dyn PolicyResolver>,
    /// Live agent processes. Without it no session has background work.
    pub sessions: Want<dyn Sessions>,
    /// Without it no run waits for a rewind.
    pub queue: Want<dyn QueueControl>,
    /// Without it no worktree is being prepared.
    pub holds: Want<dyn WorkspaceHolds>,
    /// Without it every agent is enabled.
    pub settings: Want<dyn SettingsReader>,
    /// Without it a thread stays on the provider instance it started with.
    pub handoffs: Want<dyn ContextHandoffs>,
    /// Without it a delegated child takes no message after its result: its
    /// parent would not hear of the answer.
    pub delegation: Want<dyn DelegationHooks>,
}

/// The handler of `message.dispatch`.
pub struct MessageDispatch {
    services: Services,
}

impl MessageDispatch {
    pub fn new(services: Services) -> Self {
        Self { services }
    }
}

#[async_trait]
impl CommandHandler for MessageDispatch {
    async fn decide(&self, cx: &mut Decide<'_>, command: &Command) -> Result<(), DispatchError> {
        if let Command::Client(client) = command
            && let ClientCommand::MessageDispatch(message) = client.as_ref()
        {
            return dispatch::run(&self.services, cx, command, message).await;
        }
        if let Command::Internal(internal) = command
            && let InternalCommand::RunOutputSubmit { run_id, value, .. } = internal.as_ref()
        {
            return output::submit(cx, command, run_id, value).await;
        }
        Err(refuse::unbuilt(cx, command, command.kind()))
    }

    async fn before_locks(
        &self,
        reads: &dyn Reads,
        command: &Command,
        place: &mut Place,
    ) -> Result<(), DispatchError> {
        if let Some(holds) = self.services.holds.get()
            && let Command::Client(client) = command
            && let ClientCommand::MessageDispatch(message) = client.as_ref()
        {
            return worktree::ensure(holds.as_ref(), reads, command, message, place).await;
        }
        Ok(())
    }
}

pub struct CmdMessage;

impl Feature for CmdMessage {
    fn name(&self) -> &'static str {
        "cmd-message"
    }

    fn register(&self, app: &mut Registry) {
        app.slot::<EnvironmentCapabilities>().announce(&[
            "freshContext",
            // A message's context records are kept and told to the agent.
            "inlineMessageContext",
            // A client that sees this reads no thread before it sends: how a
            // message joins a running turn (`deliveryIntent`), whether a new
            // model is another provider, and whether a checkpoint can be gone
            // back to are decided here.
            "serverResolvedCommandContext",
        ]);
        let services = Services {
            adapters: app.wants::<dyn AdapterCatalog>(),
            policy: app.wants::<dyn PolicyResolver>(),
            sessions: app.wants::<dyn Sessions>(),
            queue: app.wants::<dyn QueueControl>(),
            holds: app.wants::<dyn WorkspaceHolds>(),
            settings: app.wants::<dyn SettingsReader>(),
            handoffs: app.wants::<dyn ContextHandoffs>(),
            delegation: app.wants::<dyn DelegationHooks>(),
        };
        QueuedMessages::register(services.clone(), app);
        let message = Arc::new(MessageDispatch::new(services));
        app.command("message.dispatch", message.clone());
        app.command("run.output.submit", message);
    }
}
