//! The SQL fold.

use talia_model::{StoredEvent, Timestamp};
use talia_store::WriteTx;

use crate::error::{Cause, FoldError};

/// Writes what `events` change in the read tables, in order, inside the
/// caller's transaction, and records the last sequence as projected at `now`
/// (`ProjectionStore.ts`, `applyStoredEvents`).
///
/// # Errors
///
/// The first event that cannot be applied; the transaction must roll back.
pub fn apply(tx: &WriteTx<'_>, events: &[StoredEvent], now: Timestamp) -> Result<(), FoldError> {
    let _ = (tx, now);
    match events.first() {
        None => Ok(()),
        Some(stored) => Err(FoldError::Apply {
            event_type: stored.event.body.kind(),
            cause: Box::new(Cause::NotBuilt),
        }),
    }
}
