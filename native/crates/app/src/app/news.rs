//! What of the window moves although nobody pressed anything, decided in one place: the list of
//! threads ([`list_motion`]), the messages over the window, the offer to undo, and the end of a
//! conversation that an agent writes ([`Lines::follow`]).
//! Everything else that a server says or a timer brings lands at once, and so does all that a
//! message changes when it is sent, and all that goes with a turn when it ends. Only its answer goes up
//! to its place ([`fold_closes`]).
//!
//! [`list_motion`]: super::list_motion
//! [`Lines::follow`]: crate::line_stays::Lines::follow
//! [`fold_closes`]: super::fold_closes

use std::cell::RefCell;

use rune::{Tx, WakeKey};
use talia_native_parts::notice;
use talia_native_parts::values::{OFFER, quick};

use super::turn_ends::{Turn, one_ended};
use super::{App, Main};
use crate::line_stays::{Ground, STANDS};
use crate::notices_view;

/// The wake of the look at a conversation that glides to its end.
const STANDS_WAKE: WakeKey = WakeKey::new(306);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Place {
    Threads,
    Messages,
    Undo,
    /// The end of a conversation that somebody reads at. Nothing in the window is drawn as this
    /// place: it is scrolled, and Rune does that only in a drawing that may move.
    End,
}

#[derive(Default)]
pub(crate) struct News {
    pub places: talia_native_parts::news::News<Place>,
    /// How often the window has heard what there is: the number of the drawing that follows.
    pub heard: u64,
    drawn: RefCell<Drawn>,
    /// The messages that were on their way when it was drawn last.
    sent: RefCell<Vec<String>>,
    /// The turns that ran then.
    turns: RefCell<Vec<Turn>>,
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
    // A row that unfolds would not show its words for a tenth of a second, and the server's news of
    // the turn would cut it short: the message stands, the field is empty and small, in one frame.
    let sent = app.main().map_or_else(Vec::new, |main| {
        main.sent_messages().map(str::to_owned).collect()
    });
    let before = app.news.sent.replace(sent);
    let sent = app.news.sent.borrow();
    if sent.iter().any(|one| !before.contains(one)) {
        app.news.places.hold();
    }
    // A turn that ends while one types would fade out and sink with the letter, and else goes at
    // once: a key is no reason for it.
    let turns = app.main().map_or_else(Vec::new, Main::turns_shown);
    let before = app.news.turns.replace(turns);
    if one_ended(&before, &app.news.turns.borrow()) {
        app.news.places.hold();
    }
}

/// After all that was heard, and before it is drawn: the conversations whose end is read go along
/// with what their agents add. Nothing moves while a button is held, as by who selects words: it goes
/// on afterwards. True when the way to an end has to be drawn.
pub(super) fn follow_ends(app: &mut App, clock: f64, tx: &mut Tx) -> bool {
    let ground = Ground {
        still: app.still.get() || app.away || app.soft.get(),
        held: app.pointer.is_down(clock),
        now: app.time(),
    };
    let (mut asks, mut goes) = (false, false);
    let away = app.each_on_window(|app| {
        let found = { app.main_mut() }.map(|main| main.follow_ends(ground, tx));
        let [sets_out, on_its_way, away] = found.unwrap_or_default();
        asks |= sets_out;
        goes |= sets_out | on_its_way;
        away
    });
    if asks {
        app.news.places.ask(Place::End, tx, notice::curve());
    }
    if goes {
        // Nothing else looks whether it gets any further.
        tx.wake_at_unix_key(STANDS_WAKE, ground.now + STANDS);
    }
    away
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
