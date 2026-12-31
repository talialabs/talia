//! The limit that the thread list warns of, over every paired server: the lowest that is not
//! hidden (`SidebarUsageLimitWarning.tsx`).

use std::cell::Cell;

use rune::Tx;
use talia_native_client::hidden_limits::hides;
use talia_native_client::limits::{Tight, tightest};

use super::notices::Notice;
use super::{App, Main};

/// The warning's room at the foot of the thread list. It is made and given back only while the
/// pointer is elsewhere: a server's answer would else move the rows under it, and a press would
/// open another thread.
#[derive(Default)]
pub(crate) struct Room {
    /// The pointer is on the thread list.
    pointed: Cell<bool>,
    kept: Cell<bool>,
    /// The room is to change once the pointer leaves.
    waits: Cell<bool>,
}

impl Room {
    /// Whether there is room for the warning in what is drawn now. `wanted`: there is one.
    pub(crate) fn is_kept(&self, wanted: bool) -> bool {
        if !self.pointed.get() {
            self.kept.set(wanted);
        }
        self.waits.set(self.kept.get() != wanted);
        self.kept.get()
    }

    /// The list is not drawn, and will not hear that the pointer leaves it.
    pub(crate) fn away(&self) {
        self.pointed.set(false);
    }
}

/// The pointer comes to the thread list, or leaves it.
pub(crate) fn pointed(app: &mut App, on: bool, tx: &mut Tx) {
    let room = &app.low_limit_room;
    room.pointed.set(on);
    if on || !room.waits.get() {
        tx.live_only();
    }
}

impl App {
    #[must_use]
    pub fn low_limit(&self, main: &Main) -> Option<Tight> {
        let screens = self.every_screen(main);
        let servers = screens.filter_map(|(_, screen)| screen.limits_read());
        tightest(servers, self.now, |one| {
            hides(&self.hidden_limits, one, self.now)
        })
    }

    /// "Hide until it resets".
    pub(crate) fn hide_limit(&mut self, limit: &Tight) {
        let now = self.time();
        let saved = self.store.hide_limit(limit, now);
        self.hidden_limits =
            talia_native_client::hidden_limits::hide(self.hidden_limits.clone(), limit, now);
        if let (Err(error), Some(main)) = (saved, self.main_mut()) {
            let notice = Notice::error("The dismissal is not saved");
            main.notify(notice.text(error.to_string()));
        }
    }
}
