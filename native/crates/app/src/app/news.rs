//! What of the window moves although nobody pressed anything, decided in one place: the list of
//! threads ([`list_motion`]), the messages over the window, and the offer to undo.
//! Everything else that a server says or a timer brings lands at once.
//!
//! [`list_motion`]: super::list_motion

use std::cell::RefCell;

use rune::Tx;
use talia_native_parts::notice;
use talia_native_parts::values::{OFFER, quick};

use super::App;
use crate::notices_view;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Place {
    Threads,
    Messages,
    Undo,
}

#[derive(Default)]
pub(crate) struct News {
    pub places: talia_native_parts::news::News<Place>,
    drawn: RefCell<Drawn>,
}

/// What stood on the window when it was drawn last.
#[derive(Default, PartialEq, Eq)]
struct Drawn {
    /// The messages, by their server and their number.
    messages: Vec<(String, u64)>,
    undo: bool,
}

impl Drawn {
    fn of(app: &App) -> Self {
        Self {
            messages: notices_view::standing(app),
            undo: { app.main() }.is_some_and(|main| app.newest_undo(main).is_some()),
        }
    }
}

/// The window is drawn.
pub(crate) fn drawing(app: &App) {
    app.news.places.begin();
    app.news.drawn.replace(Drawn::of(app));
}

/// At the end of what the window heard: messages and offers that came or went by themselves move.
pub(super) fn tick(app: &App, tx: &mut Tx) {
    let now = Drawn::of(app);
    let before = app.news.drawn.replace(now);
    let now = app.news.drawn.borrow();
    let welcome = { app.main() }.is_none_or(|main| main.first_run.welcome.is_some());
    if app.still.get() || app.away || welcome {
        return;
    }
    if before.messages != now.messages {
        app.news.places.ask(Place::Messages, tx, notice::curve());
    }
    if before.undo != now.undo {
        app.news.places.ask(Place::Undo, tx, quick(OFFER));
    }
}
