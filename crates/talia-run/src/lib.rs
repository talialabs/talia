//! One turn of an agent, from the prompt to the end of the run
//! (upstream: `RunExecutionService`, `ProviderEventIngestor`).
//!
//! The crate provides [`RunExecutor`], and [`SessionEventStore`] for events
//! outside of any turn. A caller that has a run stored as
//! running and a session open passes both to `start_root_run`; from then on
//! this crate ends the run, whatever happens.
#![forbid(unsafe_code)]

mod bounds;
mod executor;
mod finish;
mod hub;
mod ingest;
mod items;
mod job;
mod launches;
mod pictures;
mod rewind;
mod routing;
mod streaming;
mod turn;
mod work;

use std::sync::Arc;

use talia_agent_scope::AgentScopes;
use talia_app::{Feature, Registry};
use talia_kernel::{
    CheckpointScopes, DelegateLaunches, Dispatcher, Env, EventSink, HubResets, MediaSizes,
    ProviderSnapshots, Reads, RunExecutor, SessionEventStore, Sessions, SettingsReader,
    VcsStatusRefresh,
};
use talia_provider::AppContextNotes;
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;

use executor::Executor;
use ingest::Ingestor;
use job::Services;

/// Register it after the feature that provides [`Sessions`]: the stop hooks
/// run in reverse, and closing the sessions first would look to the running
/// turns like agents that died.
pub struct RunFeature;

impl Feature for RunFeature {
    fn name(&self) -> &'static str {
        "run"
    }

    fn register(&self, app: &mut Registry) {
        let ingestor = Arc::new(Ingestor {
            sink: app.needs::<dyn EventSink>(),
            reads: app.needs::<dyn Reads>(),
            dispatcher: app.needs::<dyn Dispatcher>(),
            env: app.needs::<Env>(),
            scopes: app.wants::<AgentScopes>(),
            snapshots: app.wants::<dyn ProviderSnapshots>(),
            hub_resets: app.wants::<dyn HubResets>(),
            vcs: app.wants::<dyn VcsStatusRefresh>(),
        });
        app.provides::<dyn SessionEventStore>(Arc::clone(&ingestor) as Arc<dyn SessionEventStore>);
        let services = Arc::new(Services {
            ingestor,
            sessions: app.needs::<dyn Sessions>(),
            settings: app.needs::<dyn SettingsReader>(),
            checkpoints: app.wants::<dyn CheckpointScopes>(),
            app_notes: app.wants::<dyn AppContextNotes>(),
            launches: app.wants::<dyn DelegateLaunches>(),
            media_sizes: app.wants::<dyn MediaSizes>(),
            tasks: TaskTracker::new(),
            stopping: CancellationToken::new(),
        });
        app.provides::<dyn RunExecutor>(Arc::new(Executor(Arc::clone(&services))));
        app.on_stop(move || {
            let services = Arc::clone(&services);
            async move {
                services.stopping.cancel();
                services.tasks.close();
                services.tasks.wait().await;
                Ok(())
            }
        });
    }
}
