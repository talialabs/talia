//! Which rows of the sidebar's lists are in sight. A list also builds some rows beyond its edges, and
//! a sign that moves in one of those would have the window drawn for nothing: there it rests.

use std::cell::Cell;
use std::collections::HashMap;
use std::ops::Range;

use rune::El;

use crate::app::App;

/// The rows in sight, by the key of their list.
#[derive(Default)]
pub struct Sight {
    rows: HashMap<&'static str, Range<usize>>,
    /// The row that is drawn now is out of sight.
    hidden: Cell<bool>,
    /// A row with a linked issue was drawn, in sight or not: which are seen is to be known.
    linked: Cell<bool>,
}

impl Sight {
    /// True when that is something else than before.
    fn note(&mut self, list: &'static str, rows: Range<usize>) -> bool {
        self.rows.insert(list, rows.clone()) != Some(rows)
    }

    pub(crate) fn begin(&self) {
        self.linked.set(false);
    }

    /// A row with a linked issue is drawn. True when it is in sight.
    pub(crate) fn sees_linked(&self) -> bool {
        self.linked.set(true);
        !self.hidden.get()
    }

    /// A list that said nothing yet may have all of its rows in sight.
    fn hides(&self, list: &str, row: usize) -> bool {
        self.rows.get(list).is_some_and(|rows| !rows.contains(&row))
    }
}

/// `el`, a list that says which of its rows are in sight. It has to stand after its rows.
pub(crate) fn watched(list: &'static str, el: El) -> El {
    el.on_visible_rows(move |app: &mut App, rows| {
        // Without a sign that moves, or an issue to be read, nothing is drawn by it.
        let drawn = app.sight.linked.get() || app.looks.iter().any(|look| look.signs.get());
        app.sight.note(list, rows) && drawn
    })
}

/// A row of a watched list: its signs rest while it is out of sight.
pub(crate) fn row(app: &App, list: &str, at: usize, draw: impl FnOnce() -> El) -> El {
    let hidden = app.sight.hides(list, at);
    rest(app, app.away || hidden);
    app.sight.hidden.set(hidden);
    let drawn = draw();
    app.sight.hidden.set(false);
    rest(app, app.away);
    drawn
}

fn rest(app: &App, on: bool) {
    for look in &app.looks {
        look.away.set(on);
    }
}

#[cfg(test)]
mod tests {
    use super::Sight;

    #[test]
    fn only_a_list_that_said_so_hides_rows() {
        let mut sight = Sight::default();
        assert!(!sight.hides("threads", 9));
        assert!(sight.note("threads", 2..5));
        assert!(!sight.note("threads", 2..5));
        let hidden: Vec<_> = (0..7).filter(|at| sight.hides("threads", *at)).collect();
        assert_eq!(hidden, [0, 1, 5, 6]);
        assert!(!sight.hides("shelves", 0));
    }
}
