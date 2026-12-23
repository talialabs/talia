//! Upstream's workflows: definition files that a Node process runs, with their
//! runs, waits and threads kept here. `docs/design/as-built/talia-workflows.md`.

mod agent;
mod definitions;
mod engine;
mod error;
mod exec;
mod forge;
mod hooks;
mod host;
mod linked;
mod opened;
mod pools;
mod prune;
mod references;
mod rpc;
mod runs;
mod service;
mod signals;
mod steps;
mod store;
mod streams;
#[cfg(test)]
mod tests;
mod triggers;
mod turns;
mod view;
mod waits;
mod watcher;

use std::sync::Arc;

use futures_util::StreamExt as _;
use talia_app::{Feature, Phase, Registry, ServerOptions};
use talia_auth::LinkSessions;
use talia_kernel::LinkedEnvironments;
use talia_kernel::{
    Dispatcher, Env, IssueActions, ProviderSnapshots, PullRequestActions, Reads, ServerLaunches,
    SettingsReader, WorkflowRuns, WorktreeRestore,
};
use talia_milestones::Hub;
use talia_shell::ProjectShells;
use talia_store::Store;

use crate::service::{Ports, Service};

/// The `workflows.*` methods. It needs `Store`, `Env` and `ServerOptions`, and
/// wants `SettingsReader`, without which workflows are off, and `LinkSessions`,
/// which names who answered a question. Agent steps want `ServerLaunches`,
/// `Dispatcher`, `Reads`, `ProjectShells` and `ProviderSnapshots`.
/// The `opened` triggers want `IssueActions`, `PullRequestActions` and
/// `ProjectShells`.
pub struct WorkflowsFeature;

impl Feature for WorkflowsFeature {
    fn name(&self) -> &'static str {
        "workflows"
    }

    fn register(&self, app: &mut Registry) {
        let service = Arc::new(Service::new(Ports {
            store: app.needs::<Store>(),
            env: app.needs::<Env>(),
            hub: app.wants::<Hub>(),
            options: app.needs::<ServerOptions>(),
            settings: app.wants::<dyn SettingsReader>(),
            clients: app.wants::<dyn LinkSessions>(),
            launches: app.wants::<dyn ServerLaunches>(),
            dispatcher: app.wants::<dyn Dispatcher>(),
            reads: app.wants::<dyn Reads>(),
            providers: app.wants::<dyn ProviderSnapshots>(),
            projects: app.wants::<dyn ProjectShells>(),
            worktrees: app.wants::<dyn WorktreeRestore>(),
            linked: app.wants::<dyn LinkedEnvironments>(),
            issues: app.wants::<dyn IssueActions>(),
            pull_requests: app.wants::<dyn PullRequestActions>(),
        }));
        rpc::register(app, &service);
        app.provides::<dyn WorkflowRuns>(Arc::new(agent::AgentRuns(service.clone())));
        let started = service.clone();
        app.on_start(Phase::Background, move |_| {
            let service = started.clone();
            async move {
                let mut changes = service
                    .ports
                    .settings
                    .get()
                    .map(|settings| settings.changes());
                tokio::spawn(async move {
                    service.turn().await;
                    let Some(changes) = changes.as_mut() else {
                        return;
                    };
                    while changes.next().await.is_some() {
                        service.turn().await;
                    }
                });
                Ok(())
            }
        });
        app.on_stop(move || {
            let service = service.clone();
            async move {
                service.stop().await;
                Ok(())
            }
        });
    }
}
