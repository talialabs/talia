//! The coarse changes worth telling somebody about (`apps/server/src/milestones`):
//! a turn ended, an agent or a workflow run waits for a person, a guest asked
//! something, a watched pull request woke its thread, a run started or ended. `docs/design/as-built/talia-milestones.md`.

mod event;
mod filter;
mod hub;
mod threads;

use std::sync::Arc;

use talia_app::{Feature, Phase, Registry};
use talia_kernel::{Env, OrchestrationRegistry as _, Reads};

pub use crate::event::{
    Actor, ActorKind, InputKind, Milestone, PullRequest, Subject, ThreadNews, ThreadRef,
    WorkflowNews, WorkflowRun,
};
pub use crate::filter::Filter;
pub use crate::hub::{Followed, From, Hub, Item, KEPT, Page, Positioned, SUBSCRIBER_BACKLOG};
pub use crate::threads::ThreadMilestones;

/// Provides the [`Hub`] that the MCP server reads and workflows publish to, and
/// feeds it what happens to threads. It needs `Env` and wants `Reads`, without
/// which nothing is told of threads.
pub struct MilestonesFeature;

impl Feature for MilestonesFeature {
    fn name(&self) -> &'static str {
        "milestones"
    }

    fn register(&self, app: &mut Registry) {
        let env = app.needs::<Env>();
        let hub = Arc::new(Hub::new(env.clone()));
        app.provides::<Hub>(Arc::clone(&hub));
        let threads = Arc::new(ThreadMilestones::new(env, app.wants::<dyn Reads>(), hub));
        app.reactor(Arc::clone(&threads) as Arc<dyn talia_kernel::Reactor>);
        // After recovery: what it repairs happened before this server was up.
        app.on_start(Phase::StartWorkers, move |_| {
            threads.since();
            async { Ok(()) }
        });
    }
}
