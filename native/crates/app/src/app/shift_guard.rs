//! A row the list has just moved by itself takes no press (`Sidebar.shiftGuard.ts`): a press that
//! was on its way when a thread settled, woke or arrived above it would land on its neighbour.
//!
//! The web app reads each row's place off the page; here it is the row's place in the order of the
//! list. It counts as the list's own move only where it follows news from a server and no press,
//! menu entry or sent message of the person.

use std::sync::Arc;

use talia_native_client::tidy::Pick;
use talia_native_client::time::Millis;

/// `MOVED_ROW_PRESS_DELAY_MS`, and `OWN_INPUT_WINDOW_MS`.
const DELAY: Millis = 500;

#[derive(Debug, Default)]
pub struct Guard {
    order: Vec<Pick>,
    moved: Vec<(Pick, Millis)>,
    input: Option<Millis>,
    /// The person did something, and a server said something, since the list was last drawn.
    own: bool,
    news: bool,
    /// Some of that news was a whole list, not what changed in one.
    whole: bool,
    /// The shelves that were open when it was drawn.
    shelves: [bool; 3],
}

impl Guard {
    /// A server's list is another; `told`: it said what changed.
    pub(crate) fn news(&mut self, told: bool) {
        self.news = true;
        self.whole |= !told;
    }

    /// Servers said what changed in the list, and none sent it whole.
    pub(crate) fn is_told(&self) -> bool {
        self.news && !self.whole
    }

    /// Whether the list that is drawn next can move there from the one that stands: not one that
    /// fills, nor where a shelf opens or closes.
    pub(crate) fn moves(&self, order: &[Pick], shelves: [bool; 3]) -> bool {
        self.shelves == shelves && !self.order.is_empty() && self.order != order
    }

    /// The person did something that may move rows.
    pub(crate) fn own(&mut self) {
        self.own = true;
    }

    /// The list is drawn in `order`. Whether a change from the one before may be seen moving: it
    /// was not sent whole, and no shelf opened or closed.
    pub(crate) fn seen(&mut self, order: Vec<Pick>, shelves: [bool; 3], now: Millis) -> bool {
        let may = !std::mem::take(&mut self.whole) && self.shelves == shelves;
        self.shelves = shelves;
        if std::mem::take(&mut self.own) {
            self.input = Some(now);
        }
        let news = std::mem::take(&mut self.news);
        self.moved.retain(|(_, at)| now - *at < DELAY);
        if order == self.order {
            return may;
        }
        let own = !news || self.input.is_some_and(|at| now - at < DELAY);
        // A list filling from empty slid nothing under the pointer.
        if !self.order.is_empty() {
            for (place, pick) in order.iter().enumerate() {
                if self.order.get(place) == Some(pick) {
                    continue;
                }
                // The latest move decides.
                self.moved.retain(|(one, _)| one != pick);
                if !own {
                    self.moved.push((pick.clone(), now));
                }
            }
        }
        self.order = order;
        may
    }

    /// Whether a press of the pointer on this row counts. One that does is the person's own.
    pub(crate) fn press(&mut self, server: &Arc<str>, thread: &str, now: Millis) -> bool {
        let moved = self
            .moved
            .iter()
            .any(|(one, at)| one.server == *server && one.thread == thread && now - *at < DELAY);
        if !moved {
            self.input = Some(now);
        }
        !moved
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHUT: [bool; 3] = [false; 3];

    fn pick(thread: &str) -> Pick {
        Pick {
            server: Arc::from("here"),
            thread: thread.to_owned(),
        }
    }

    fn drawn(threads: &[&str]) -> Vec<Pick> {
        threads.iter().map(|one| pick(one)).collect()
    }

    fn takes(guard: &mut Guard, thread: &str, now: Millis) -> bool {
        guard.press(&Arc::from("here"), thread, now)
    }

    #[test]
    fn a_row_the_server_moved_takes_no_press_for_half_a_second() {
        let mut guard = Guard::default();
        guard.seen(drawn(&["a", "b"]), SHUT, 0);
        guard.news(true);
        guard.seen(drawn(&["new", "a", "b"]), SHUT, 1_000);
        assert!(!takes(&mut guard, "a", 1_499));
        assert!(!takes(&mut guard, "new", 1_100));
        assert!(takes(&mut guard, "a", 1_500));
        // A row that stayed where it was takes it at once.
        guard.news(true);
        guard.seen(drawn(&["new", "a"]), SHUT, 3_000);
        assert!(takes(&mut guard, "a", 3_001));
    }

    #[test]
    fn what_the_person_moved_takes_a_press_at_once() {
        let mut guard = Guard::default();
        guard.seen(drawn(&["a", "b"]), SHUT, 0);
        // Settled by the person: the server's answer moves the next row up.
        guard.own();
        guard.seen(drawn(&["a", "b"]), SHUT, 1_000);
        guard.news(true);
        guard.seen(drawn(&["b"]), SHUT, 1_200);
        assert!(takes(&mut guard, "b", 1_201));
        // Folding a shelf is no news from a server.
        guard.seen(drawn(&["a", "b"]), SHUT, 5_000);
        assert!(takes(&mut guard, "b", 5_001));
    }

    #[test]
    fn the_list_moves_where_a_server_said_what_changed() {
        let mut guard = Guard::default();
        let two = drawn(&["a", "b"]);
        guard.news(true);
        assert!(!guard.moves(&two, SHUT), "a list that fills");
        guard.seen(two.clone(), SHUT, 0);
        assert!(!guard.is_told());
        guard.news(true);
        assert!(guard.is_told());
        assert!(!guard.moves(&two, SHUT), "the same list");
        assert!(guard.moves(&drawn(&["b"]), SHUT));
        assert!(guard.moves(&drawn(&["b", "a"]), SHUT));
        let opened = [false, false, true];
        assert!(!guard.moves(&drawn(&["b", "a"]), opened), "a shelf opened");
        // Another server sent its whole list in the same moment.
        guard.news(false);
        assert!(!guard.is_told());
        assert!(!guard.seen(drawn(&["b"]), SHUT, 1), "it came whole");
        guard.news(true);
        assert!(guard.is_told());
        assert!(guard.seen(two.clone(), SHUT, 2));
        assert!(!guard.seen(two, opened, 3), "a shelf opened");
    }
}
