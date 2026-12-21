use async_trait::async_trait;
use talia_model::*;

use crate::error::Cause;

/// Which events a background reader needs (`ReactorEventStream`). Streaming text
/// is most of the traffic and few readers want it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum EventFilter {
    #[default]
    All,
    /// Without `message.updated` and `node.updated`.
    WithTurnItems,
    /// Also without `turn-item.updated`.
    Lifecycle,
}

impl EventFilter {
    pub fn includes(self, body: &EventBody) -> bool {
        match body {
            EventBody::MessageUpdated(_) | EventBody::NodeUpdated(_) => self == Self::All,
            EventBody::TurnItemUpdated(_) => self != Self::Lifecycle,
            _ => true,
        }
    }
}

/// Follows committed events. The engine runs `handle` for one thread's events
/// one after another and for different threads at the same time. An error is
/// logged and the next event follows; a reactor is not a place for work that
/// must survive a crash, that is an effect.
#[async_trait]
pub trait Reactor: Send + Sync {
    fn name(&self) -> &'static str;
    fn filter(&self) -> EventFilter {
        EventFilter::Lifecycle
    }
    /// Cheap check on the event alone, before anything is queued.
    fn wants(&self, event: &StoredEvent) -> bool;
    async fn handle(&self, event: &StoredEvent) -> Result<(), Cause>;
}
