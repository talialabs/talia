//! The in-memory fold.

use talia_kernel::Overlay;
use talia_model::{Event, ThreadRecords};

/// `applyToProjection` over the pending events of one thread.
#[derive(Clone, Copy, Debug, Default)]
pub struct MemoryOverlay;

impl Overlay for MemoryOverlay {
    fn apply(&self, records: &mut ThreadRecords, events: &[Event]) {
        let _ = (records, events);
    }
}
