use std::sync::Arc;

use talia_model::*;
use talia_prims::{Clock, UuidSource};

/// Time and chance, for everything that decides or writes.
#[derive(Clone)]
pub struct Env {
    pub clock: Arc<dyn Clock>,
    pub uuids: Arc<dyn UuidSource>,
}

impl Env {
    pub fn now(&self) -> Timestamp {
        Timestamp::from_epoch_millis(self.clock.now_millis())
            .expect("the clock is within the years JavaScript can write")
    }

    /// `event:<uuidv7>`; later ids sort after earlier ones.
    pub fn event_id(&self) -> EventId {
        EventId::new(talia_prims::ids::event(&self.uuids.v7())).expect("the id has a prefix")
    }
}
