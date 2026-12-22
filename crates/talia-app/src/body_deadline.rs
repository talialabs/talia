//! What the server's limits on the body of a request depend on, and the
//! handlers know: whether whoever sends it is let in, and whether it is an
//! upload that may take as long as it takes.

use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};

use axum::http::Extensions;

const VOUCHED: u8 = 1;
const LIFTED: u8 = 2;

/// A switch the server puts on each request that has a body.
///
/// A body counts as a stranger's until somebody vouches for the request: it
/// then has seconds to arrive, and only so many of them may be on their way at
/// once. Whatever checks a credential (a session, a ticket, a signed address, a
/// hook's token) vouches once it is good, before the body is read. A route that
/// forgets to is safe, and too strict for slow clients.
#[derive(Clone, Debug, Default)]
pub struct BodyDeadline(Arc<AtomicU8>);

impl BodyDeadline {
    /// The sender may be here: the ordinary limit counts.
    pub fn vouch(&self) {
        self.0.fetch_max(VOUCHED, Ordering::AcqRel);
    }

    /// [`vouch`](Self::vouch) for the request with these extensions, if it has
    /// a body.
    pub fn vouch_for(extensions: &Extensions) {
        if let Some(switch) = extensions.get::<Self>() {
            switch.vouch();
        }
    }

    #[must_use]
    pub fn vouched(&self) -> bool {
        self.0.load(Ordering::Acquire) >= VOUCHED
    }

    /// An upload taken as large has no limit on the whole of it
    /// (`allowLongUpload`).
    pub fn lift(&self) {
        self.0.fetch_max(LIFTED, Ordering::AcqRel);
    }

    #[must_use]
    pub fn lifted(&self) -> bool {
        self.0.load(Ordering::Acquire) >= LIFTED
    }
}
