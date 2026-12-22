//! Why a parse ends early, and the flag that ends one from outside.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// Why reading stops.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Stop {
    /// A limit was reached: what was read is kept, with a notice.
    Truncated,
    /// The limit on the nodes of one XML part, which text parts survive.
    NodeLimit,
    /// The file is not a document this reads.
    Invalid(&'static str),
    /// The caller gave up, as upstream kills its worker.
    Cancelled,
    /// A search has its answer; never leaves the function that asked.
    Enough,
}

pub(crate) type Flow<T = ()> = Result<T, Stop>;

/// Set when the time for a parse is over. The parser never reads a clock: it
/// looks here wherever its work can grow faster than the file.
#[derive(Debug, Clone, Default)]
pub struct Cancel(Arc<AtomicBool>);

impl Cancel {
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    pub(crate) fn check(&self) -> Flow {
        if self.0.load(Ordering::Relaxed) {
            Err(Stop::Cancelled)
        } else {
            Ok(())
        }
    }
}
