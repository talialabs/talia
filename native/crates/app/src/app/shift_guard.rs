//! A row the list has just moved by itself takes no press (`Sidebar.shiftGuard.ts`): a press that
//! was on its way when a thread settled, woke or arrived above it would land on its neighbour.
//!
//! The web app reads each row's place off the page; here it is the row's place in the order of the
//! list. It counts as the list's own move only where it follows news from a server and no press,
//! menu entry or sent message of the person.

use std::collections::HashMap;
use std::sync::Arc;

use talia_native_client::tidy::Pick;
use talia_native_client::time::Millis;
use talia_native_parts::list;

/// `MOVED_ROW_PRESS_DELAY_MS`, and `OWN_INPUT_WINDOW_MS`.
const DELAY: Millis = 500;

fn names(pick: &Pick) -> (&str, &str) {
    (&pick.server, &pick.thread)
}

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
    /// How often each row went across the others: it goes by another name each time, or the list
    /// would slide it over them.
    turns: HashMap<Pick, u32>,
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

    /// Whether the list that is drawn next moves there from the one that stands: not one that
    /// fills, nor where a shelf opens or closes, nor where most of it changes at once.
    pub(crate) fn moves(&mut self, order: &[Pick], shelves: [bool; 3]) -> bool {
        if self.shelves != shelves {
            return false;
        }
        let from: Vec<_> = self.order.iter().map(names).collect();
        let to: Vec<_> = order.iter().map(names).collect();
        let Some(change) = list::change(&from, &to).filter(|it| it.fading <= list::MOST) else {
            return false;
        };
        let crossing: Vec<Pick> = { change.crossing.iter() }
            .filter_map(|row| order.iter().find(|pick| names(pick) == *row))
            .cloned()
            .collect();
        for row in crossing {
            *self.turns.entry(row).or_default() += 1;
        }
        true
    }

    /// The name of a row in the list, from the one it is known by.
    pub(crate) fn row_key(&self, server: &Arc<str>, thread: &str, key: &str) -> String {
        let turn = if self.turns.is_empty() {
            None
        } else {
            self.turns.get(&Pick {
                server: Arc::clone(server),
                thread: thread.to_owned(),
            })
        };
        turn.map_or_else(|| key.to_owned(), |turn| format!("{key}~{turn}"))
    }

    pub(crate) fn is_drawn(&self, row: &Pick) -> bool {
        self.order.contains(row)
    }

    /// The person did something that may move rows.
    pub(crate) fn own(&mut self) {
        self.own = true;
    }

    /// The list is drawn in `order`.
    pub(crate) fn seen(&mut self, order: Vec<Pick>, shelves: [bool; 3], now: Millis) {
        self.whole = false;
        self.shelves = shelves;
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
        let known = |guard: &Guard, thread: &str| guard.row_key(&Arc::from("here"), thread, thread);
        assert!(guard.moves(&drawn(&["b", "a"]), SHUT));
        // One of the two went across the other, and comes as another row.
        let names = [known(&guard, "a"), known(&guard, "b")];
        assert_eq!(names, ["a", "b~1"]);
        let opened = [false, false, true];
        assert!(!guard.moves(&drawn(&["b", "a"]), opened), "a shelf opened");
        // Another server sent its whole list in the same moment.
        guard.news(false);
        assert!(!guard.is_told());
        guard.seen(two, SHUT, 1);
        guard.news(true);
        assert!(guard.is_told());
    }

    #[test]
    fn a_list_that_changes_nearly_whole_does_not_move() {
        let many = |from: usize, to: usize| -> Vec<Pick> {
            (from..to).map(|at| pick(&at.to_string())).collect()
        };
        let mut guard = Guard::default();
        guard.seen(many(0, 60), SHUT, 0);
        assert!(guard.moves(&many(20, 80), SHUT));
        assert!(!guard.moves(&many(21, 81), SHUT));
    }
}
