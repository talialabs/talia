//! When the list of threads moves (`Sidebar.motion.ts`), decided in one place for every way a row
//! can come, go or change its place, in the cards and in the short list.
//!
//! It moves with every change of what is listed: what a server says, what the person folds,
//! settles or begins to write, and a snooze that is over. It does not where it is loaded or comes
//! whole again, where a shelf or a section opens or closes, where one list takes the place of the
//! other ([`super::shift_guard`]). While a row is on the pointer only what gives way to it moves.
//!
//! What a press changes Rune moves by itself. What a server says or a timer brings reaches the
//! window without one, and lands at once unless it asks to move: here it asks. Everything beside the
//! list still lands at once ([`super::news`]), as the buttons of a question, which never move under
//! the pointer. Only the end of a conversation asks too.

use rune::Tx;
use talia_native_parts::list;

use super::news::Place;
use super::{App, tidy};

/// Whether anything moves in this window's list now.
pub(crate) fn may_move(app: &App) -> bool {
    may_glide(app) && !app.is_dragging_row()
}

/// Whether what is dragged, and what gives way to it, moves in it.
pub(crate) fn may_glide(app: &App) -> bool {
    !app.still.get() && !app.away
}

/// After every server on the window was heard, `changed`: there is something new to draw. A list
/// that is another now moves there. Whether it does.
pub(super) fn tick(app: &App, changed: bool, tx: &mut Tx) -> bool {
    let Some(main) = app.main() else {
        return false;
    };
    // What was found stands in the place of the list, and the welcome in that of the window.
    let welcomed = main.first_run.welcome.is_some() && main.settings_page().is_none();
    let listed = !main.sidebar_hidden && !welcomed && main.thread_query().is_empty();
    if !listed || !may_move(app) || !(changed || main.list_has_news()) {
        return false;
    }
    let shape = tidy::shape(app, main, &app.one_list(main));
    let moves = main.list_would_move(&tidy::placed(app), shape);
    if moves {
        app.news.places.ask(Place::Threads, tx, list::curve());
    }
    moves
}
