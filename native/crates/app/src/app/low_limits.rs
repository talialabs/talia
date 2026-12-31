//! The limit that the thread list warns of, over every paired server: the lowest that is not
//! hidden (`SidebarUsageLimitWarning.tsx`).

use std::cell::Cell;

use rune::{Tx, WakeKey};
use talia_native_client::hidden_limits::hides;
use talia_native_client::limits::{Tight, tightest};
use talia_native_client::time::Millis;

use super::notices::Notice;
use super::{App, Main};

/// A pointer that has not moved for this long is only left lying there: it presses nothing unseen.
const RESTS: Millis = 5_000;
const WAKE: WakeKey = WakeKey::new(300);

/// The warning's room at the foot of the thread list. It is made and given back only while nobody
/// is about to press there: a server's answer would else move the rows under the pointer, and a
/// press would open another thread.
#[derive(Default)]
pub(crate) struct Room {
    /// How far the list reaches from the left; 0 while it is not drawn.
    wide: Cell<f32>,
    /// Where the pointer was moved to or pressed last, from the left, and when. None once a key was
    /// pressed after that: the hands are on the keyboard.
    pointer: Cell<Option<(f32, Millis)>>,
    kept: Cell<bool>,
    /// The room is to change once it may.
    waits: Cell<bool>,
}

impl Room {
    /// The pointer moved or pressed. True where the list may have waited for just that.
    pub(crate) fn pointed(&self, x: f32, now: Millis) -> bool {
        self.pointer.set(Some((x, now)));
        self.waits.get() && x >= self.wide.get()
    }

    /// A key was pressed. True where the list may have waited for that.
    pub(crate) fn typed(&self) -> bool {
        self.pointer.set(None);
        self.waits.get()
    }

    /// Until when the pointer counts as being about to press in the list.
    fn until(&self, now: Millis) -> Option<Millis> {
        let (x, moved) = self.pointer.get()?;
        let due = moved + RESTS;
        (x < self.wide.get() && now < due).then_some(due)
    }

    /// The list is not drawn. Drawn again it has the room that it needs then.
    pub(crate) fn away(&self) {
        self.wide.set(0.0);
    }
}

/// Wakes the window when the warning may come or go, and says when it is to be drawn for that.
pub(super) fn tick(app: &App, now: Millis, tx: &mut Tx) -> bool {
    let room = &app.low_limit_room;
    let Some(main) = app.main().filter(|_| room.wide.get() > 0.0) else {
        return false;
    };
    if app.list_menu_is_open(main) {
        // What closes it draws the list.
        return false;
    }
    match room.until(now).filter(|_| !app.away) {
        Some(due) => {
            if app.low_limit(main).is_some() != room.kept.get() {
                tx.wake_at_unix_key(WAKE, due);
            }
            false
        }
        None => room.waits.get(),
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

    /// Whether there is room for the warning in the list that is drawn now, this wide. `wanted`:
    /// there is one.
    pub(crate) fn low_limit_has_room(&self, main: &Main, wide: f32, wanted: bool) -> bool {
        let room = &self.low_limit_room;
        let new = room.wide.replace(wide) == 0.0;
        let busy = !self.away && room.until(self.time()).is_some();
        if new || !(busy || self.list_menu_is_open(main)) {
            room.kept.set(wanted);
        }
        room.waits.set(room.kept.get() != wanted);
        room.kept.get()
    }

    /// A key was pressed: the pointer is left alone.
    pub(crate) fn typed_beside_the_list(&self, tx: &mut Tx) {
        if self.low_limit_room.typed() {
            tx.wake_at_unix_key(WAKE, self.time());
        }
    }

    /// The menu of a row, a group or a folder is open: it stands beside what it is about.
    fn list_menu_is_open(&self, main: &Main) -> bool {
        self.group_menu(main).is_some()
            || self.folder_menu(main).is_some()
            || (self.every_screen(main)).any(|(_, screen)| screen.row_menu().is_some())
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
