//! When the list of threads moves (`Sidebar.motion.ts`), decided in one place for every way a row
//! can come, go or change its place.
//!
//! What a server says reaches the window without a press, and such a change lands at once unless
//! it asks to move. Here it asks, when the news change the list the person looks at: not for a list
//! that is loaded or comes whole again, nor for a shelf that opens or closes, nor under a row
//! that is dragged. Everything beside the list still lands at once ([`news::still`]): what
//! is streamed, and the buttons of a question, never move under the pointer.

use std::cell::Cell;
use std::rc::Rc;

use rune::{El, ScrollPos, Tx, el};
use talia_native_client::tidy::Pick;
use talia_native_parts::{list, news};

use super::{App, Main, tidy};
use crate::sidebar::{LIST_TOP, PITCH};

/// How far the list and its shelves are scrolled, by the name of each.
#[derive(Clone, Debug, Default)]
pub(crate) struct Scrolled(Rc<[Cell<f32>; 4]>);

const PLACES: [&str; 4] = [LIST_TOP, "Working", "Snoozed", "Settled"];

impl Scrolled {
    fn of(&self, place: &str) -> Option<&Cell<f32>> {
        let at = PLACES.iter().position(|one| *one == place)?;
        self.0.get(at)
    }

    /// Of a shelf: its start, which stays in its place while rows come below it.
    pub(crate) fn start(place: &str) -> El {
        el().key(format!("{place}-start")).h(0.0)
    }

    /// Hears where `viewport` is scrolled to.
    pub(crate) fn heard(&self, place: &'static str, viewport: El) -> El {
        let all = self.clone();
        viewport.on_scroll_offset(move |at: ScrollPos| {
            if let Some(cell) = all.of(place) {
                cell.set(at.offset[1]);
            }
        })
    }

    fn at(&self, place: &str) -> f32 {
        self.of(place).map_or(0.0, Cell::get)
    }

    /// Rune opens the room of a row that comes only in a list that is told what keeps its place:
    /// the start where the person sees it, else the first row they see.
    fn hold(&self, app: &App, main: &Main, order: &[Pick], tx: &mut Tx) {
        for shelf in PLACES.iter().skip(1) {
            if self.at(shelf) < 1.0 {
                tx.keep_on_screen(format!("{shelf}-start"));
            }
        }
        let scrolled = self.at(LIST_TOP);
        if scrolled < 1.0 {
            tx.keep_on_screen(LIST_TOP);
            return;
        }
        if super::short_list::on(main) {
            let row = app.short_list(main).row_below(scrolled, |it| {
                main.stays_in_list(&Pick {
                    server: std::sync::Arc::clone(&it.server),
                    thread: it.row.id.clone(),
                })
            });
            if let Some(thread) = row {
                tx.keep_on_screen(format!("{thread}/card"));
            }
            return;
        }
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "a number of rows"
        )]
        let first = (scrolled / PITCH).ceil() as usize;
        if let Some(row) = order.iter().skip(first).find(|row| main.stays_in_list(row)) {
            tx.keep_on_screen(format!("{}/card", row.thread));
        }
    }
}

/// After every server on the window was heard: a list the news changed moves. Whether it does.
pub(super) fn tick(app: &App, tx: &mut Tx) -> bool {
    let Some(main) = app.main() else {
        return false;
    };
    if app.still.get() || app.away || main.sidebar_hidden || app.is_dragging_row() {
        return false;
    }
    if !main.list_is_told() {
        return false;
    }
    let order = tidy::placed(app);
    let moves = main.list_would_move(&order, tidy::open_shelves(app));
    if moves {
        news::move_with(tx, list::curve());
        app.list_scrolled.hold(app, main, &order, tx);
        app.list_moves.set(true);
    }
    moves
}
