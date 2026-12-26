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
mod webhook;

use std::sync::Arc;

use async_trait::async_trait;
use talia_app::{EnvironmentCapabilities, Feature, Phase, Registry};
use talia_kernel::{Cause, OrchestrationRegistry as _, ScheduledTaskTools, TaskHooks, ThreadTasks};
use talia_model::{ProjectId, ThreadId};
use talia_prims::{SystemRandom, Zone};

pub use error::TaskError;
pub use run::Ran;
pub use service::{Ports, Schedules, TaskList};

#[async_trait]
impl ThreadTasks for Schedules {
    async fn move_to_project(
        &self,
        thread_ids: &[ThreadId],
        project_id: &ProjectId,
    ) -> Result<(), Cause> {
        self.move_thread_tasks(thread_ids, project_id)
            .await
            .map_err(talia_kernel::cause)
    }

    async fn next_run_in(&self, task_id: &str, thread_id: &ThreadId) -> Result<Option<i64>, Cause> {
        self.next_run_of(task_id, thread_id)
            .await
            .map_err(talia_kernel::cause)
    }
}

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
        app.slot::<EnvironmentCapabilities>().announce(&[
            "oneTimeSchedules",
            "scheduledTaskThreadModes",
            "scheduledTaskSendMode",
            "scheduledTaskGateScripts",
        ]);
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
            scratch: app.wants(),
            ceiling: app.wants(),
            secrets: app.wants(),
            relay: app.wants(),
            random: Arc::new(SystemRandom),
        };
        let schedules = Schedules::new(ports, self.zone.clone());
        app.provides::<dyn ThreadTasks>(Arc::new(schedules.clone()));
        rpc::register(app, &schedules);
        app.provides::<dyn ScheduledTaskTools>(Arc::new(schedules.clone()));
        app.provides::<dyn TaskHooks>(Arc::new(schedules.clone()));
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
