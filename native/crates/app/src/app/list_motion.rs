//! When the list of threads moves (`Sidebar.motion.ts`), decided in one place for every way a row
//! can come, go or change its place.
//!
//! What a server says reaches the window without a press, and such a change lands at once unless
//! it asks to move. Here it asks, when the news change the list the person looks at: not for a list
//! that is loaded or comes whole again, nor for a shelf that opens or closes, nor under a row
//! that is dragged. Everything beside the list still lands at once ([`super::news`]): what
//! is streamed, and the buttons of a question, never move under the pointer.

use rune::Tx;
use talia_native_parts::list::{self, Rows};

use super::news::Place;
use super::{App, tidy};

/// The list of threads and its shelves, each with its rows.
#[derive(Clone, Default)]
pub(crate) struct Lists {
    pub threads: Rows,
    pub working: Rows,
    pub snoozed: Rows,
    pub settled: Rows,
}

impl Lists {
    fn all(&self) -> [&Rows; 4] {
        [&self.threads, &self.working, &self.snoozed, &self.settled]
    }

    /// None of them is on the window.
    pub(crate) fn away(&self) {
        for rows in self.all() {
            rows.away();
        }
    }

    /// The key in the window of the row that is known by `row`.
    pub(crate) fn key_of(&self, row: &str) -> String {
        let known = self.all().into_iter().find_map(|rows| rows.key_of(row));
        known.unwrap_or_else(|| row.to_owned())
    }
}

/// Whether anything moves in this window's list now.
pub(crate) fn may_move(app: &App) -> bool {
    !app.still.get() && !app.away && !app.is_dragging_row()
}

/// After every server on the window was heard: a list the news changed moves. Whether it does.
pub(super) fn tick(app: &App, tx: &mut Tx) -> bool {
    let Some(main) = app.main() else {
        return false;
    };
    if !may_move(app) || main.sidebar_hidden || !main.list_is_told() {
        return false;
    }
    let order = tidy::drawn(app);
    let moves = main.list_would_move(&order, tidy::open_shelves(app));
    if moves {
        app.news.places.ask(Place::Threads, tx, list::curve());
    }
    moves
}
