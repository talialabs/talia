//! Scheduled tasks (`scheduledTasks/` upstream): their storage, their
//! schedules and the RPC methods of the web app.

mod cleanup;
mod error;
mod gate;
mod outcome;
mod port;
mod recovery;
mod rows;
mod rpc;
mod run;
pub mod schedule;
mod send;
mod service;
mod sql;
mod timing;

use std::sync::Arc;

use talia_app::{Feature, Phase, Registry};
use talia_kernel::{OrchestrationRegistry as _, ScheduledTaskTools};
use talia_prims::Zone;

pub use error::TaskError;
pub use run::Ran;
pub use service::{Ports, Schedules, TaskList};

/// The scheduled tasks of the server.
pub struct SchedulesFeature {
    /// The zone fixed times are read in: the machine's.
    zone: Zone,
}

impl Default for SchedulesFeature {
    fn default() -> Self {
        Self {
            zone: Zone::system(),
        }
    }
}

impl Feature for SchedulesFeature {
    fn name(&self) -> &'static str {
        "schedules"
    }

    fn register(&self, app: &mut Registry) {
        let ports = Ports {
            store: app.needs(),
            env: app.needs(),
            reads: app.needs(),
            sink: app.needs(),
            dispatcher: app.needs(),
            intake: app.wants(),
            launches: app.wants(),
            settings: app.wants(),
            projects: app.wants(),
            outbox: app.wants(),
            worktrees: app.wants(),
            ceiling: app.wants(),
        };
        let schedules = Schedules::new(ports, self.zone.clone());
        rpc::register(app, &schedules);
        app.provides::<dyn ScheduledTaskTools>(Arc::new(schedules.clone()));
        app.effect(
            "scheduled-tasks.cleanup",
            Arc::new(cleanup::Cleanup(schedules.clone())),
        );
        let tasks = schedules.clone();
        app.on_start(Phase::Recover, move |_| {
            let tasks = tasks.clone();
            async move {
                tasks.recover().await;
                Ok(())
            }
        });
        let tasks = schedules.clone();
        app.on_start(Phase::Background, move |_| {
            let tasks = tasks.clone();
            async move {
                drop(tasks.spawn(tasks.clone().keep_time()));
                Ok(())
            }
        });
        app.on_stop(move || {
            let tasks = schedules.clone();
            async move {
                tasks.shutdown().await;
                Ok(())
            }
        });
    }
}
