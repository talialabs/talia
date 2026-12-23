//! What the server's limits on a request and its connection depend on, and the
//! handlers know: whether whoever sends it is let in, and whether it is an
//! upload that may take as long as it takes.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};

use axum::http::Extensions;

const VOUCHED: u8 = 1;
const LIFTED: u8 = 2;

#[derive(Debug, Default)]
struct Switch {
    level: AtomicU8,
    crowded: AtomicBool,
    pauses: AtomicBool,
}

/// A switch the server puts on each request.
///
/// A body counts as a stranger's until somebody vouches for the request: it
/// then has seconds to arrive, and only so many of them may be on their way at
/// once. Whatever checks a credential (a session, a ticket, the address of an
/// upload, a hook's token) vouches once it is good, before the body is read. A route that
/// forgets to is safe, and too strict for slow clients.
///
/// The connection goes by the last of its requests: one that nobody vouched for
/// counts among the strangers', which are limited, and is closed when its client
/// stops reading, unless [that is allowed](Self::allow_pauses_for).
#[derive(Clone, Debug, Default)]
pub struct BodyDeadline(Arc<Switch>);

impl BodyDeadline {
    /// The sender may be here: the ordinary limit counts.
    pub fn vouch(&self) {
        self.0.level.fetch_max(VOUCHED, Ordering::AcqRel);
    }

    /// [`vouch`](Self::vouch) for the request with these extensions.
    pub fn vouch_for(extensions: &Extensions) {
        if let Some(switch) = extensions.get::<Self>() {
            switch.vouch();
        }
    }

    #[must_use]
    pub fn vouched(&self) -> bool {
        self.0.level.load(Ordering::Acquire) >= VOUCHED
    }

    /// An upload taken as large has no limit on the whole of it
    /// (`allowLongUpload`).
    pub fn lift(&self) {
        self.0.level.fetch_max(LIFTED, Ordering::AcqRel);
    }

    #[must_use]
    pub fn lifted(&self) -> bool {
        self.0.level.load(Ordering::Acquire) >= LIFTED
    }

    /// The client may stop reading the answer and go on later, as a player does
    /// that was paused. Its connection still counts as a stranger's: an address
    /// that opens a file without a session may have been passed on.
    pub fn allow_pauses_for(extensions: &Extensions) {
        if let Some(switch) = extensions.get::<Self>() {
            switch.0.pauses.store(true, Ordering::Release);
        }
    }

    #[must_use]
    pub fn pauses_allowed(&self) -> bool {
        self.vouched() || self.0.pauses.load(Ordering::Acquire)
    }

    /// Strangers hold all the connections they may have, and this request is on
    /// one more: it is only answered if somebody vouches for it.
    pub fn crowd(&self) {
        self.0.crowded.store(true, Ordering::Release);
    }

    #[must_use]
    pub fn crowded(&self) -> bool {
        self.0.crowded.load(Ordering::Acquire)
    }
}
