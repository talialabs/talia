//! What acts on a live session after a command decided it: the policy a turn
//! runs with, and the outbox effects that stop a turn, answer a question, steer
//! and detach. The sessions themselves are `talia-sessions`'.
//!
//! - `policy`: `RuntimePolicy.ts`.

mod policy;

use std::sync::Arc;

use talia_app::{Feature, Registry};
use talia_kernel::{
    ForgeEnvironment, InstanceModes, ManagedCeiling, PolicyResolver, ProjectFolders,
    SettingsReader, ThreadFolders,
};

pub use policy::{Policy, PolicyError, PolicySources};

/// Provides [`PolicyResolver`].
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
    }
}
