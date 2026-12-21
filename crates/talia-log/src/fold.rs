use talia_model::{Event, StoredEvent, TurnItemId};
use talia_store::WriteTx;

pub type FoldError = Box<dyn std::error::Error + Send + Sync>;

/// What the log asks of `talia-fold` inside its transaction. Both calls run on
/// the writer thread and must not wait for anything.
pub trait Fold: Send + Sync + 'static {
    /// Gives every turn item its place (`TurnItemPositionStore.normalize`),
    /// before the events are stored. `move_to_end` puts that item after the
    /// last one of its run.
    fn place(
        &self,
        tx: &WriteTx<'_>,
        events: &mut [Event],
        move_to_end: Option<&TurnItemId>,
    ) -> Result<(), FoldError>;

    /// Applies stored events to the read tables, and records how far they are
    /// applied (`ProjectionStore.applyStoredEvents`). Not called with none.
    fn apply(&self, tx: &WriteTx<'_>, events: &[StoredEvent]) -> Result<(), FoldError>;
}
