//! What the server's limits on a request and its connection depend on, and the
//! handlers know: whether whoever sends it is let in, and whether it is an
//! upload that may take as long as it takes.

use std::any::Any;
use std::fmt;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use axum::http::Extensions;
use tokio_util::sync::CancellationToken;

const VOUCHED: u8 = 1;
const LIFTED: u8 = 2;

#[derive(Debug, Default)]
struct Switch {
    level: AtomicU8,
    crowded: AtomicBool,
    pauses: AtomicBool,
    guest: AtomicBool,
    pass: Mutex<Option<GuestPass>>,
}

/// What lets in somebody who is no user of this server, only the guest of a
/// part of it. Whoever gives it counts the connections it is for: each keeps
/// its pass until its next request or its end.
pub struct GuestPass {
    /// Dropped when the connection is the guest's no more.
    pub place: Box<dyn Any + Send + Sync>,
    /// Ends the connection, also while its client reads nothing.
    pub ended: CancellationToken,
}

impl fmt::Debug for GuestPass {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GuestPass").finish_non_exhaustive()
    }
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
/// stops reading, unless [that is allowed](Self::allow_pauses_for). A
/// [guest's](Self::vouch_for_guest) is in between: no stranger's, and closed in
/// the same way.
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

    /// The sender may be here as a guest: the connection takes no place of the
    /// strangers', and may not stop reading.
    pub fn vouch_for_guest(extensions: &Extensions, pass: GuestPass) {
        if let Some(switch) = extensions.get::<Self>() {
            switch.0.guest.store(true, Ordering::Release);
            *switch.pass() = Some(pass);
            switch.vouch();
        }
    }

    fn pass(&self) -> std::sync::MutexGuard<'_, Option<GuestPass>> {
        self.0.pass.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// For the connection, once the request is answered.
    #[must_use]
    pub fn take_pass(&self) -> Option<GuestPass> {
        self.pass().take()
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
        let is_guest = self.0.guest.load(Ordering::Acquire);
        (self.vouched() && !is_guest) || self.0.pauses.load(Ordering::Acquire)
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
