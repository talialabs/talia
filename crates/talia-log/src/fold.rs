use talia_model::{Event, StoredEvent, Timestamp, TurnItemId};
use talia_store::WriteTx;

pub type FoldError = Box<dyn std::error::Error + Send + Sync>;

/// What the log asks of the read tables inside its transaction. The server
/// uses [`Tables`]; a test can watch or fail the calls. Both run on the writer
/// thread.
pub trait ReadTables: Send + Sync + 'static {
    /// Gives every turn item its place, before the events are stored.
    /// `move_to_end` puts that item after the last one of its run.
    fn place(
        &self,
        tx: &WriteTx<'_>,
        events: &mut [Event],
        move_to_end: Option<&TurnItemId>,
    ) -> Result<(), FoldError>;

    /// Applies stored events, and records how far they are applied at `now`.
    /// Not called with none.
    fn apply(
        &self,
        tx: &WriteTx<'_>,
        events: &[StoredEvent],
        now: Timestamp,
    ) -> Result<(), FoldError>;
}

/// `talia-fold`.
pub struct Tables;

impl ReadTables for Tables {
    fn place(
        &self,
        tx: &WriteTx<'_>,
        events: &mut [Event],
        move_to_end: Option<&TurnItemId>,
    ) -> Result<(), FoldError> {
        Ok(talia_fold::place(tx, events, move_to_end)?)
    }

    fn apply(
        &self,
        tx: &WriteTx<'_>,
        events: &[StoredEvent],
        now: Timestamp,
    ) -> Result<(), FoldError> {
        Ok(talia_fold::apply(tx, events, now)?)
    }
}
