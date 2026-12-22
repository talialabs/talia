//! What acts on a live session after a command decided it: the policy a turn
//! runs with, and the outbox effects that stop a turn, add a message to it, answer
//! a question, and change the model or title.
//! The sessions themselves are `talia-sessions`'.
//!
//! - `policy`: `RuntimePolicy.ts`.
//! - `control`: the turn an effect is about, and stopping it.
//! - `steer`: a message for a turn that runs.
//! - `apply`: a new model or title for a live session.
//! - `detach`: a thread leaves its session.
//! - `effects`: the effects, with the commands that follow them.
//! - `continuations`: a run for an agent that goes on by itself.

mod apply;
mod continuations;
mod control;
mod detach;
mod effects;
mod policy;
mod steer;

use std::sync::Arc;

use talia_app::{Feature, Need, Phase, Registry, Want};
use talia_kernel::{
    Dispatcher, Env, EventSink, ForgeEnvironment, InstanceModes, ManagedCeiling, McpCredentials,
    OrchestrationRegistry, PolicyResolver, ProjectFolders, Reads, Sessions, SettingsReader,
    ThreadFolders, TurnStarter,
};
use talia_provider::{AppContextNotes, Continuations};

pub use continuations::ContinuationService;
pub use effects::Effects;
pub use policy::{Policy, PolicyError, PolicySources};

/// What the effects call.
#[derive(Clone)]
pub struct Services {
    pub env: Need<Env>,
    pub reads: Need<dyn Reads>,
    pub sink: Need<dyn EventSink>,
    pub sessions: Need<dyn Sessions>,
    pub dispatcher: Need<dyn Dispatcher>,
    pub settings: Need<dyn SettingsReader>,
    pub turns: Need<dyn TurnStarter>,
    pub credentials: Want<dyn McpCredentials>,
    /// What MCP apps told the model, which goes with each steer.
    pub app_notes: Want<dyn AppContextNotes>,
}

/// Provides [`PolicyResolver`] and handles the effects of [`Effects::TYPES`].
pub struct SessionEffects;

impl Feature for SessionEffects {
    fn name(&self) -> &'static str {
        "session-effects"
    }

    fn register(&self, app: &mut Registry) {
        let policy = Policy::new(PolicySources {
            projects: app.needs::<dyn ProjectFolders>(),
            settings: app.needs::<dyn SettingsReader>(),
            ceiling: app.wants::<dyn ManagedCeiling>(),
            modes: app.wants::<dyn InstanceModes>(),
            folders: app.wants::<dyn ThreadFolders>(),
            forge: app.wants::<dyn ForgeEnvironment>(),
        });
        app.provides::<dyn PolicyResolver>(Arc::new(policy));
        let services = Services {
            env: app.needs::<Env>(),
            reads: app.needs::<dyn Reads>(),
            sink: app.needs::<dyn EventSink>(),
            sessions: app.needs::<dyn Sessions>(),
            dispatcher: app.needs::<dyn Dispatcher>(),
            settings: app.needs::<dyn SettingsReader>(),
            turns: app.needs::<dyn TurnStarter>(),
            credentials: app.wants::<dyn McpCredentials>(),
            app_notes: app.wants::<dyn AppContextNotes>(),
        };
        let requests = Arc::new(Continuations::default());
        app.provides::<Continuations>(Arc::clone(&requests));
        let continuations = Arc::new(ContinuationService::new(services.clone(), requests));
        app.reactor(continuations.clone());
        app.on_start(Phase::StartWorkers, move |stop| {
            let continuations = continuations.clone();
            tokio::spawn(async move { stop.run_until_cancelled(continuations.run()).await });
            async { Ok(()) }
        });
        for (kind, handler) in effects::handlers(services) {
            app.effect(kind, handler);
        }
    }
}
