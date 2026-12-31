//! A row the list has just moved by itself takes no press (`Sidebar.shiftGuard.ts`): a press that
//! was on its way when a thread settled, woke or arrived above it would land on its neighbour.
//!
//! The web app reads each row's place off the page; here it is the row's place in the order of the
//! list. It counts as the list's own move only where it follows news from a server and no press,
//! menu entry or sent message of the person.
//!
//! The headings of the shelves are guarded too, and after a sent message as well: the thread then
//! leaves for Working, the headings come up by a row, and a press on its way to the next thread
//! would open a shelf.

use std::sync::Arc;

use talia_native_client::tidy::Pick;
use talia_native_client::time::Millis;

use crate::steady::SHOWN_FOR;

/// `MOVED_ROW_PRESS_DELAY_MS`, and `OWN_INPUT_WINDOW_MS`.
const DELAY: Millis = 500;

/// Which list it is, and what of it the person has open: a bit for each. Where another one is set
/// or taken away the list lands at once.
pub(crate) type Shape = u16;

/// Where the headings of Working, Snoozed and Settled are.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Headings {
    /// Which of the shelves the person has open.
    pub(crate) open: [bool; 3],
    /// How many lines the list has above each heading.
    pub(crate) above: [usize; 3],
}

#[derive(Debug, Default)]
pub struct Guard {
    order: Vec<Pick>,
    moved: Vec<(Pick, Millis)>,
    input: Option<Millis>,
    /// The person did something, and a server said something, since the list was last drawn.
    own: bool,
    news: bool,
    /// The next change lands at once: some of that news was a whole list, not what changed in one,
    /// or a row was let go.
    whole: bool,
    /// What was open of it when it was drawn.
    shape: Shape,
    headings: Headings,
    /// When each heading was last moved by anything but a shelf that was opened or closed.
    slid: [Option<Millis>; 3],
    /// When something at the foot of the list last came or went, which moves all of it by points and
    /// leaves the order as it is.
    foot: Option<Millis>,
}

impl Guard {
    /// A server's list is another; `told`: it said what changed.
    pub(crate) fn news(&mut self, told: bool) {
        self.news = true;
        self.whole |= !told;
    }

    /// The next change lands at once.
    pub(crate) fn lands(&mut self) {
        self.whole = true;
    }

    /// A server said something of its list since it was drawn.
    pub(crate) fn has_news(&self) -> bool {
        self.news
    }

    /// Whether the list that is drawn next can move there from the one that stands: not one that
    /// fills or came whole, nor where a shelf opens or closes.
    pub(crate) fn moves(&self, order: &[Pick], shape: Shape) -> bool {
        !self.whole && self.shape == shape && !self.order.is_empty() && self.order != order
    }

    /// The person did something that may move rows.
    pub(crate) fn own(&mut self) {
        self.own = true;
    }

    /// The list is drawn in `order`. Whether a change from the one before may be seen moving: it
    /// was not sent whole, and no shelf opened or closed.
    pub(crate) fn seen(&mut self, order: Vec<Pick>, shape: Shape, now: Millis) -> bool {
        let may = !std::mem::take(&mut self.whole) && self.shape == shape;
        self.shape = shape;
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

    /// The headings are drawn there. Goes before [`Guard::seen`], which takes the list as drawn.
    pub(crate) fn heads(&mut self, headings: Headings, now: Millis) {
        let was = std::mem::replace(&mut self.headings, headings);
        // Neither a list that fills nor a shelf the person turns takes a press away.
        if self.order.is_empty() || was.open != headings.open {
            return;
        }
        for (at, slid) in self.slid.iter_mut().enumerate() {
            if was.above[at] != headings.above[at] {
                *slid = Some(now);
            }
        }
    }

    /// Something at the foot of the list came or went.
    pub(crate) fn foot(&mut self, now: Millis) {
        self.foot = Some(now);
        self.slid = [Some(now); 3];
    }

    /// Whether the list as a whole stands still long enough for a press of the pointer to count.
    pub(crate) fn stands(&self, now: Millis) -> bool {
        self.foot.is_none_or(|at| now - at >= DELAY)
    }

    /// Whether a press of the pointer on the heading of this shelf counts.
    pub(crate) fn takes_heading(&self, shelf: usize, now: Millis) -> bool {
        let slid = self.slid.get(shelf).copied().flatten();
        slid.is_none_or(|at| now - at >= SHOWN_FOR)
    }

    /// Whether a press of the pointer on this row counts. One that does is the person's own.
    pub(crate) fn press(&mut self, server: &Arc<str>, thread: &str, now: Millis) -> bool {
        let moved = !self.stands(now)
            || self.moved.iter().any(|(one, at)| {
                one.server == *server && one.thread == thread && now - *at < DELAY
            });
        if !moved {
            self.input = Some(now);
        }
        !moved
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHUT: Shape = 0;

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
    fn a_heading_that_slid_takes_no_press_also_after_a_sent_message() {
        let at = |above| Headings {
            open: [false; 3],
            above,
        };
        let mut guard = Guard::default();
        guard.heads(at([2, 3, 4]), 0);
        guard.seen(drawn(&["a", "b"]), SHUT, 0);
        assert!(guard.takes_heading(0, 1), "a list that fills");
        guard.own();
        guard.heads(at([1, 3, 4]), 1_000);
        guard.seen(drawn(&["b"]), SHUT, 1_000);
        assert!(!guard.takes_heading(0, 1_000 + SHOWN_FOR - 1));
        assert!(guard.takes_heading(0, 1_000 + SHOWN_FOR));
        assert!(guard.takes_heading(1, 1_001), "it stayed where it was");
        // The person opens Working: Snoozed, further down now, takes the next press.
        let open = [true, false, false];
        guard.heads(
            Headings {
                open,
                above: [1, 9, 10],
            },
            5_000,
        );
        assert!(guard.takes_heading(1, 5_001));
    }

    #[test]
    fn nothing_takes_a_press_after_the_foot_of_the_list_came_or_went() {
        let mut guard = Guard::default();
        guard.seen(drawn(&["a", "b"]), SHUT, 0);
        assert!(guard.stands(1) && takes(&mut guard, "a", 1));
        guard.foot(1_000);
        assert!(!guard.stands(1_499));
        assert!(!takes(&mut guard, "a", 1_499));
        assert!(!guard.takes_heading(2, 1_000 + SHOWN_FOR - 1));
        assert!(guard.stands(1_500));
        assert!(takes(&mut guard, "a", 1_500));
        assert!(guard.takes_heading(2, 1_000 + SHOWN_FOR));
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
    fn the_list_moves_unless_it_came_whole_or_a_shelf_turned() {
        let mut guard = Guard::default();
        let two = drawn(&["a", "b"]);
        guard.news(true);
        assert!(!guard.moves(&two, SHUT), "a list that fills");
        guard.seen(two.clone(), SHUT, 0);
        assert!(!guard.has_news());
        guard.news(true);
        assert!(guard.has_news());
        assert!(!guard.moves(&two, SHUT), "the same list");
        assert!(guard.moves(&drawn(&["b"]), SHUT));
        assert!(guard.moves(&drawn(&["b", "a"]), SHUT));
        let opened = 1;
        assert!(!guard.moves(&drawn(&["b", "a"]), opened), "a shelf opened");
        // Another server sent its whole list in the same moment.
        guard.news(false);
        assert!(!guard.moves(&drawn(&["b"]), SHUT), "it came whole");
        assert!(!guard.seen(drawn(&["b"]), SHUT, 1), "it came whole");
        // No server says that a snooze is over, or that something is written in a new thread.
        assert!(guard.moves(&two, SHUT));
        assert!(guard.seen(two.clone(), SHUT, 2));
        assert!(!guard.seen(two, opened, 3), "a shelf opened");
    }
}
