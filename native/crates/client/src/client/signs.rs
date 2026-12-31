//! How often a server gave a sign of life. Read by who has another reason to think that the line is
//! dead, and must not cut one that lives: the state alone goes on saying "connected" for up to 15
//! seconds after the last word.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

/// Counted up by each frame, each connection that opens, and each that ends otherwise than by silence;
/// also when the machine has slept, as the silence from before that proves nothing.
/// Nobody is woken for it. Two are equal when they are of the same client.
#[derive(Clone, Debug, Default)]
pub struct Signs(Arc<AtomicU64>);

impl Signs {
    pub(super) fn add(&self) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }

    #[must_use]
    pub fn count(&self) -> u64 {
        self.0.load(Ordering::Relaxed)
    }
}

impl PartialEq for Signs {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for Signs {}
