//! What acts on a live session after a command decided it: the policy a turn
//! runs with, and the outbox effects that stop a turn and answer a question.
//! The sessions themselves are `talia-sessions`'.
//!
//! - `policy`: `RuntimePolicy.ts`.
//! - `control`: the turn an effect is about, and stopping it.
//! - `effects`: the effects, with the commands that follow them.

mod control;
mod effects;
mod policy;

use std::sync::Arc;

use talia_app::{Feature, Need, Registry};
use talia_kernel::{
    Dispatcher, Env, EventSink, ForgeEnvironment, InstanceModes, ManagedCeiling,
    OrchestrationRegistry, PolicyResolver, ProjectFolders, Reads, Sessions, SettingsReader,
    ThreadFolders,
};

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
        };
        for (kind, handler) in effects::handlers(services) {
            app.effect(kind, handler);
        }
    }
}
