//! Which turn items belong to the running turn (`foregroundWork.ts`): a tool
//! that finishes while its run still runs cannot end background work, and the
//! run's own change asks for a fresh read anyway.

use std::collections::HashMap;

use talia_model::{Event, EventBody, RunId, RunStatus, ThreadId};
use talia_rules::TurnItemFields;

#[derive(Debug, Default)]
pub struct Foreground {
    running: HashMap<ThreadId, RunId>,
}

impl Foreground {
    /// Feed every event in commit order; true for an item of the running turn.
    pub fn follow(&mut self, event: &Event) -> bool {
        let thread = &event.thread_id;
        match &event.body {
            EventBody::RunCreated(run) | EventBody::RunUpdated(run) => {
                if run.status == RunStatus::Running {
                    self.running.insert(thread.clone(), run.id.clone());
                } else if self.running.get(thread) == Some(&run.id) {
                    self.running.remove(thread);
                }
                false
            }
            EventBody::ThreadDeleted(_) | EventBody::ThreadArchived(_) => {
                self.running.remove(thread);
                false
            }
            EventBody::TurnItemUpdated(item) => item
                .run_id()
                .is_some_and(|run| self.running.get(thread) == Some(run)),
            _ => false,
        }
    }
}
