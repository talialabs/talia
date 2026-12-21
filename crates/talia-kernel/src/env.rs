use std::sync::Arc;

use talia_model::*;

pub trait Clock: Send + Sync {
    fn now(&self) -> Timestamp;
}

/// Random ids: `allocate` of upstream's `IdAllocator.ts:397-470`.
pub trait Ids: Send + Sync {
    /// `event:<uuidv7>`; later ids sort after earlier ones.
    fn event(&self) -> EventId;
    /// A plain UUID v4, for the ids upstream builds around one.
    fn uuid(&self) -> String;
}

/// What every handler may use besides the database.
#[derive(Clone)]
pub struct Env {
    pub clock: Arc<dyn Clock>,
    pub ids: Arc<dyn Ids>,
}
