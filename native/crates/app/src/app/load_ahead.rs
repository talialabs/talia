//! A thread is loaded before it is opened (`useThreadIntentPrefetch.ts`): once the pointer rests
//! on its row, or as the button goes down on it. So the press shows its messages in its first
//! picture and not an empty page. Soon after the pointer has left it is let go; an open one is
//! followed for itself.
//!
//! Two ways of opening one have no pointer on its row by then, and keep it loaded for as long as
//! they last: its menu ("Open to the side"), and a drag into the panes. In the palette it is the
//! row that Return opens, once that has stayed the same for as long as a pointer rests. The web app
//! does none of the three, and shows an empty page.
//!
//! Each of them is a stream of the server's, so they are [`MOST`] at the most, and a list that is
//! scrolled under a pointer that rests loads nothing.

use std::sync::Arc;

use rune::{Tx, WakeKey};
use talia_native_client::client::Action;
use talia_native_client::thread::Older;
use talia_native_client::time::Millis;

use super::likely_next::{is_connected, is_there};
use super::palette::{Command, Standing};
use super::{App, Main};

pub(crate) const WAKE: WakeKey = WakeKey::new(274);
const LIKELY: WakeKey = WakeKey::new(275);
const LIT: WakeKey = WakeKey::new(305);

/// `INTENT_DELAY_MS`.
const REST: Millis = 150;
/// `RELEASE_DELAY_MS`: the press comes a little after the pointer may have left.
const LET_GO: Millis = 1_000;
/// The one under the pointer, and the one before it. The web app has no such bound.
const MOST: usize = 2;

/// A server and its thread.
type Row = (Arc<str>, String);

#[derive(Default)]
pub(crate) struct Ahead {
    over: Option<Over>,
    /// The latest last.
    held: Vec<Held>,
    /// The servers were told of some.
    told: bool,
    /// What is held though the pointer is not on its row.
    kept: Option<Row>,
    lit: Lit,
}

/// The row of the palette that Return runs.
#[derive(Default)]
struct Lit {
    /// What the rows were made of when this was last looked at.
    of: Option<Standing>,
    /// When it has stayed so for long enough.
    due: Option<Millis>,
    /// The thread that it opens.
    thread: Option<Row>,
}

/// The row under the pointer.
struct Over {
    row: Row,
    /// When it has rested there for long enough.
    due: Option<Millis>,
    /// How far the list was scrolled when that wait began.
    scrolled: f32,
}

struct Held {
    row: Row,
    /// None while the pointer is on its row.
    until: Option<Millis>,
}

impl Ahead {
    fn held(&mut self, row: &Row) -> Option<&mut Held> {
        self.held.iter_mut().find(|one| one.row == *row)
    }

    fn point(&mut self, row: Row, on: bool, now: Millis, scrolled: f32) {
        if on {
            let held = self.held(&row).map(|one| one.until = None).is_some();
            let due = (!held).then_some(now + REST);
            self.over = Some(Over { row, due, scrolled });
            return;
        }
        // The next row may have been told of first.
        self.over.take_if(|over| over.row == row);
        if let Some(one) = self.held(&row) {
            one.until = Some(now + LET_GO);
        }
    }

    fn hold(&mut self, row: Row, now: Millis) {
        let over = self.over.as_mut().filter(|over| over.row == row);
        let until = match over {
            Some(over) => {
                over.due = None;
                None
            }
            None => Some(now + LET_GO),
        };
        self.held.retain(|one| one.row != row);
        self.held.push(Held { row, until });
        let more = self.held.len().saturating_sub(MOST);
        self.held.drain(..more);
    }

    /// Holds `row` until this is called with another.
    fn keep(&mut self, row: Option<Row>, now: Millis) {
        if let Some(row) = &row {
            if self.held(row).is_none() {
                self.hold(row.clone(), now);
            }
            if let Some(one) = self.held(row) {
                one.until = None;
            }
        }
        if self.kept == row {
            return;
        }
        let Some(left) = std::mem::replace(&mut self.kept, row) else {
            return;
        };
        let pointed = self.over.as_ref().is_some_and(|over| over.row == left);
        if !pointed && let Some(one) = self.held(&left) {
            one.until = Some(now + LET_GO);
        }
    }

    /// Rune says of no pointer that it left a row when the window goes out of sight, and a row that is
    /// held would keep everything else back until the window is seen again.
    pub(super) fn let_go(&mut self) {
        self.over = None;
        self.kept = None;
        self.held.clear();
    }

    /// Returns when to look again.
    fn tick(&mut self, now: Millis, scrolled: f32) -> Option<Millis> {
        self.held
            .retain(|one| one.until.is_none_or(|until| until > now));
        let mut rested = None;
        if let Some(over) = &mut self.over
            && over.due.is_some_and(|due| due <= now)
        {
            if (over.scrolled - scrolled).abs() < 0.5 {
                rested = Some(over.row.clone());
            } else {
                over.scrolled = scrolled;
                over.due = Some(now + REST);
            }
        }
        if let Some(row) = rested {
            self.hold(row, now);
        }
        let due = self.over.as_ref().and_then(|over| over.due);
        { self.held.iter() }
            .filter_map(|one| one.until)
            .chain(due)
            .min()
    }
}

impl App {
    /// The pointer came onto a row of the list, or left it.
    pub(crate) fn point_ahead(&mut self, server: &Arc<str>, thread: &str, on: bool, tx: &mut Tx) {
        // What is passed over with something on the pointer is not pointed at, nor is what comes under
        // it in a window that nobody sees.
        if on && (self.is_dragging_row() || self.is_hidden()) {
            return;
        }
        let (now, scrolled) = (self.time(), self.rows.scrolled_by());
        let row = (Arc::clone(server), thread.to_owned());
        self.ahead.point(row, on, now, scrolled);
        self.follow_ahead(now, tx);
    }

    /// The button went down on a row of the list.
    pub(crate) fn press_ahead(&mut self, server: &Arc<str>, thread: &str, tx: &mut Tx) {
        let now = self.time();
        self.ahead
            .hold((Arc::clone(server), thread.to_owned()), now);
        self.follow_ahead(now, tx);
    }

    /// The messages of a thread on the window are on their way, or what is new in its copy is.
    /// Without a connection nothing is.
    fn is_opening(&self) -> bool {
        let screens = self
            .main()
            .into_iter()
            .flat_map(|main| self.every_screen(main));
        { screens.filter(|(_, screen)| is_connected(screen)) }
            .flat_map(|(_, screen)| screen.threads_on_screen())
            .any(|one| one.problem.is_none() && !is_there(one) || one.older == Older::Loading)
    }

    /// The thread that Return opens in the palette.
    fn lit_in_palette(&self) -> Option<Row> {
        let main = self.main()?;
        let listed = self.palette_rows(main, self.now);
        let entries = listed.groups.iter().flat_map(|group| &group.entries);
        let commands: Vec<&Command> = entries.map(|entry| &entry.command).collect();
        let at = main.palette_lit(commands.iter().copied());
        let (server, command) = match *commands.get(at)? {
            Command::There(server, command) => (server.as_str(), &**command),
            command => (self.shown_server(), command),
        };
        match command {
            Command::Thread(id, _) => Some((Arc::from(server), id.clone())),
            _ => None,
        }
    }

    /// Looks at the palette. Its rows are not made for it at every key, only once they rest.
    fn follow_lit(&mut self, now: Millis, tx: &mut Tx) {
        let of = self.main().and_then(Main::palette_standing);
        if of.is_none() {
            self.ahead.lit = Lit::default();
            return;
        }
        if self.ahead.lit.of != of {
            self.ahead.lit.of = of;
            self.ahead.lit.due = Some(now + REST);
        }
        match self.ahead.lit.due {
            Some(due) if due <= now => {
                self.ahead.lit.due = None;
                self.ahead.lit.thread = self.lit_in_palette();
            }
            Some(due) => tx.wake_at_unix_key(LIT, due),
            None => {}
        }
    }

    /// A thread that is about to be opened without the pointer on its row.
    fn kept_ahead(&self) -> Option<Row> {
        // As in `Ahead::let_go`.
        if self.is_hidden() {
            return None;
        }
        // The press that it is carried by was the last that held one.
        if self.is_dragging_row() {
            return self.ahead.held.last().map(|one| one.row.clone());
        }
        let menu = self
            .every_screen(self.main()?)
            .find_map(|(server, screen)| {
                let (row, ..) = screen.row_menu()?;
                Some((Arc::from(server), row.id.clone()))
            });
        menu.or_else(|| self.ahead.lit.thread.clone())
    }

    /// Begins what is to be loaded now, and lets go of what is not.
    pub(crate) fn follow_ahead(&mut self, now: Millis, tx: &mut Tx) {
        let scrolled = self.rows.scrolled_by();
        self.follow_lit(now, tx);
        let kept = self.kept_ahead();
        self.ahead.keep(kept, now);
        if let Some(due) = self.ahead.tick(now, scrolled) {
            tx.wake_at_unix_key(WAKE, due);
        }
        // One that the pointer asks for or that is being opened goes before those.
        let busy = !self.ahead.held.is_empty() || self.is_opening();
        if let Some(wait) = self.tick_likely(busy) {
            tx.wake_after_key(LIKELY, wait);
        }
        if self.ahead.held.is_empty() && !self.ahead.told && !self.likely.is_under_way() {
            return;
        }
        let main = self.main();
        // While another server is paired they stand behind that page.
        let behind = main.is_none().then(|| self.machines.every_parked_by_id());
        let servers: Vec<(String, Vec<String>)> = { main.into_iter() }
            .flat_map(|main| self.every_screen(main))
            .chain(behind.into_iter().flatten())
            .map(|(server, screen)| {
                // Not one that only this app has yet, nor one that is gone.
                let threads = { self.ahead.held.iter() }
                    .filter(|one| *one.row.0 == *server)
                    .filter(|one| screen.view.shell.thread(&one.row.1).is_some())
                    .map(|one| one.row.1.clone());
                let mut threads: Vec<String> = threads.collect();
                let likely = self.likely.of(server).filter(|id| !threads.contains(id));
                threads.extend(likely.cloned());
                (server.to_owned(), threads)
            })
            .collect();
        self.ahead.told = servers.iter().any(|(_, threads)| !threads.is_empty());
        for (server, threads) in servers {
            if let Some(main) = self.server_mut(&server)
                && main.ahead != threads
            {
                main.ahead.clone_from(&threads);
                main.act(Action::Ahead(threads));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(id: &str) -> Row {
        (Arc::from("one"), id.to_owned())
    }

    fn held(ahead: &Ahead) -> Vec<&str> {
        ahead.held.iter().map(|one| &*one.row.1).collect()
    }

    #[test]
    fn a_rest_of_150_ms_loads_it_and_it_is_let_go_a_second_after() {
        let mut ahead = Ahead::default();
        ahead.point(row("a"), true, 0, 0.0);
        assert_eq!(ahead.tick(149, 0.0), Some(150));
        assert!(held(&ahead).is_empty());
        assert_eq!(ahead.tick(150, 0.0), None);
        assert_eq!(held(&ahead), ["a"]);
        ahead.point(row("a"), false, 400, 0.0);
        assert_eq!(ahead.tick(1_399, 0.0), Some(1_400));
        assert_eq!(held(&ahead), ["a"]);
        assert_eq!(ahead.tick(1_400, 0.0), None);
        assert!(held(&ahead).is_empty());
    }

    #[test]
    fn a_pointer_that_comes_back_in_time_keeps_it() {
        let mut ahead = Ahead::default();
        ahead.point(row("a"), true, 0, 0.0);
        ahead.tick(150, 0.0);
        ahead.point(row("a"), false, 200, 0.0);
        ahead.point(row("a"), true, 900, 0.0);
        assert_eq!(ahead.tick(5_000, 0.0), None);
        assert_eq!(held(&ahead), ["a"]);
    }

    #[test]
    fn rows_passed_over_load_nothing_and_no_more_than_two_are_held() {
        let mut ahead = Ahead::default();
        for (at, id) in ["a", "b", "c"].into_iter().enumerate() {
            let now = 100 * at as Millis;
            ahead.point(row(id), true, now, 0.0);
            // The one before is left after the next is entered.
            if at > 0 {
                ahead.point(row(["a", "b"][at - 1]), false, now, 0.0);
            }
            ahead.tick(now, 0.0);
        }
        assert!(held(&ahead).is_empty());
        ahead.tick(350, 0.0);
        assert_eq!(held(&ahead), ["c"]);
        for (id, now) in [("d", 400), ("e", 450)] {
            ahead.hold(row(id), now);
        }
        assert_eq!(held(&ahead), ["d", "e"]);
    }

    #[test]
    fn a_list_scrolled_under_a_resting_pointer_loads_nothing_until_it_stands() {
        let mut ahead = Ahead::default();
        // So slowly that each row is under the pointer for longer than the wait.
        ahead.point(row("a"), true, 0, 0.0);
        for step in 1..10 {
            let now = 100 * step;
            ahead.tick(now, 5.0 * now as f32);
        }
        assert!(held(&ahead).is_empty());
        let due = ahead.tick(1_000, 4_500.0).expect("it waits");
        ahead.tick(due, 4_500.0);
        ahead.tick(due + REST, 4_500.0);
        assert_eq!(held(&ahead), ["a"]);
    }

    #[test]
    fn what_is_kept_stays_without_the_pointer_and_is_let_go_a_second_after() {
        let mut ahead = Ahead::default();
        ahead.point(row("a"), true, 0, 0.0);
        ahead.tick(150, 0.0);
        ahead.point(row("a"), false, 200, 0.0);
        ahead.keep(Some(row("a")), 200);
        assert_eq!(ahead.tick(9_000, 0.0), None);
        assert_eq!(held(&ahead), ["a"]);
        ahead.keep(Some(row("b")), 9_000);
        assert_eq!(held(&ahead), ["a", "b"]);
        ahead.keep(None, 9_500);
        assert_eq!(ahead.tick(10_000, 0.0), Some(10_500));
        assert_eq!(held(&ahead), ["b"]);
        ahead.tick(10_500, 0.0);
        assert!(held(&ahead).is_empty());
    }

    /// A finger has no pointer that rests or leaves.
    #[test]
    fn what_was_pressed_without_a_pointer_there_is_let_go_too() {
        let mut ahead = Ahead::default();
        ahead.hold(row("a"), 0);
        assert_eq!(ahead.tick(10, 0.0), Some(1_000));
        ahead.tick(1_000, 0.0);
        assert!(held(&ahead).is_empty());
    }
}
