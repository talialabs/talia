//! Scheduled tasks (`scheduledTasks/` upstream): their storage, their
//! schedules and the RPC methods of the web app.

mod error;
mod rows;
mod rpc;
pub mod schedule;
mod service;
mod timing;

use talia_app::{Feature, Registry};
use talia_prims::Zone;

pub use error::TaskError;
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
            worktrees: app.wants(),
            ceiling: app.wants(),
        };
        let schedules = Schedules::new(ports, self.zone.clone());
        rpc::register(app, &schedules);
    }
}
