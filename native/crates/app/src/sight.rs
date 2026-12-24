//! Which rows of the sidebar's lists are in sight. A list also builds some rows beyond its edges, and
//! a sign that moves in one of those would have the window drawn for nothing: there it rests.

use std::collections::HashMap;
use std::ops::Range;

use rune::El;

use crate::app::App;

/// The rows in sight, by the key of their list.
#[derive(Default)]
pub struct Sight(HashMap<&'static str, Range<usize>>);

impl Sight {
    /// True when that is something else than before.
    fn note(&mut self, list: &'static str, rows: Range<usize>) -> bool {
        self.0.insert(list, rows.clone()) != Some(rows)
    }

    /// A list that said nothing yet may have all of its rows in sight.
    fn hides(&self, list: &str, row: usize) -> bool {
        self.0.get(list).is_some_and(|rows| !rows.contains(&row))
    }
}

/// `el`, a list that says which of its rows are in sight. It has to stand after its rows.
pub(crate) fn watched(list: &'static str, el: El) -> El {
    el.on_visible_rows(move |app: &mut App, rows| {
        // Without a sign that moves nothing is drawn by it.
        app.sight.note(list, rows) && app.looks.iter().any(|look| look.signs.get())
    })
}

/// A row of a watched list: its signs rest while it is out of sight.
pub(crate) fn row(app: &App, list: &str, at: usize, draw: impl FnOnce() -> El) -> El {
    rest(app, app.away || app.sight.hides(list, at));
    let drawn = draw();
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
