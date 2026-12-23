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
}

impl Guard {
    /// A server sent its list anew.
    pub(crate) fn news(&mut self) {
        self.news = true;
    }

    /// The person did something that may move rows.
    pub(crate) fn own(&mut self) {
        self.own = true;
    }

    /// The list is drawn in `order`.
    pub(crate) fn seen(&mut self, order: Vec<Pick>, now: Millis) {
        if std::mem::take(&mut self.own) {
            self.input = Some(now);
        }
        let news = std::mem::take(&mut self.news);
        self.moved.retain(|(_, at)| now - *at < DELAY);
        if order == self.order {
            return;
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
        guard.seen(drawn(&["a", "b"]), 0);
        guard.news();
        guard.seen(drawn(&["new", "a", "b"]), 1_000);
        assert!(!takes(&mut guard, "a", 1_499));
        assert!(!takes(&mut guard, "new", 1_100));
        assert!(takes(&mut guard, "a", 1_500));
        // A row that stayed where it was takes it at once.
        guard.news();
        guard.seen(drawn(&["new", "a"]), 3_000);
        assert!(takes(&mut guard, "a", 3_001));
    }

    #[test]
    fn what_the_person_moved_takes_a_press_at_once() {
        let mut guard = Guard::default();
        guard.seen(drawn(&["a", "b"]), 0);
        // Settled by the person: the server's answer moves the next row up.
        guard.own();
        guard.seen(drawn(&["a", "b"]), 1_000);
        guard.news();
        guard.seen(drawn(&["b"]), 1_200);
        assert!(takes(&mut guard, "b", 1_201));
        // Folding a shelf is no news from a server.
        guard.seen(drawn(&["a", "b"]), 5_000);
        assert!(takes(&mut guard, "b", 5_001));
    }
}
