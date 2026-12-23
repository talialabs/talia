//! The switch between the server's limit on how long a body takes to arrive and
//! the one handler that is let off it.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// The time the body of a request may take to arrive, as a switch: the server
/// puts one on each request that has a body and times it, and an upload taken
/// as large turns it off (`allowLongUpload`).
#[derive(Clone, Debug, Default)]
pub struct BodyDeadline(Arc<AtomicBool>);

impl BodyDeadline {
    pub fn lift(&self) {
        self.0.store(true, Ordering::Release);
    }

    #[must_use]
    pub fn lifted(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }
}
