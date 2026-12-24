//! When the list of threads moves (`Sidebar.motion.ts`), decided in one place for every way a row
//! can come, go or change its place.
//!
//! What a server says reaches the window without a press, and such a change lands at once unless
//! it asks to move. Here it asks, when the news change the list the person looks at: not for a list
//! that is loaded or comes whole again, nor for a shelf that opens or closes, nor under a row
//! that is dragged. Everything beside the list still lands at once ([`super::news`]): what
//! is streamed, and the buttons of a question, never move under the pointer.

use rune::Tx;
use talia_native_parts::list;

use super::news::Place;
use super::{App, short_list, tidy};

/// Whether anything moves in this window's list now.
fn may_move(app: &App) -> bool {
    !app.still.get() && !app.away && !app.is_dragging_row()
}

/// After every server on the window was heard: a list the news changed moves. Whether it does.
pub(super) fn tick(app: &App, tx: &mut Tx) -> bool {
    let Some(main) = app.main() else {
        return false;
    };
    // The short list still lands at once.
    let short = short_list::on(main);
    if short || !may_move(app) || main.sidebar_hidden || !main.list_is_told() {
        return false;
    }
    let _once = app.kept_list.steady();
    let order = tidy::drawn(app);
    let moves = main.list_would_move(&order, tidy::open_shelves(main, &app.one_list(main)));
    if moves {
        app.news.places.ask(Place::Threads, tx, list::curve());
    }
    moves
}
