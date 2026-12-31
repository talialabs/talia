//! The work of a turn that ended closes in one short movement. Its steps make room for the line that
//! says how long it worked, and the answer under them would be higher in the next frame, away from
//! the eyes that read it: the rows are at their new places at once, and those from the answer on
//! come up to theirs by an offset.
//!
//! How far that is, is not counted but read: in the frame of the end the view is built once with
//! the places of the frame before, and again with the new ones ([`Closing::measure`]).

use std::cell::RefCell;
use std::time::Duration;

use rune::{Tween, memo};
use talia_native_client::thread::Kind;
use talia_native_client::timeline::Row;
use talia_native_parts::values::UNFOLD;

use super::{Entry, Main};

/// Less than this is not seen.
const LEAST: f32 = 1.0;

/// The rows that go up in one pane, from the last turn that ended in it.
pub(crate) struct Closing {
    /// The answer, by the key of its row and its number.
    from: String,
    at: usize,
    /// It and those that were under it then. What comes later is at its place.
    count: usize,
    way: RefCell<Way>,
}

#[derive(Default)]
struct Way {
    /// The drawing it is measured in; in a later one a place that changed has another cause.
    drawing: Option<u64>,
    /// Where the row lay in the conversation, and how far that was scrolled.
    before: Option<(f32, f32)>,
    moves: Option<Tween<[f32; 2]>>,
    by: f32,
    /// Another one whenever `moves` is.
    version: u64,
}

/// The answer under the line that a turn leaves in `rows` when it ends, if it was there `before`.
pub(super) fn closes(before: &[Entry], rows: &[Row]) -> Option<usize> {
    let is_line = |row: &Row| matches!(row, Row::Fold { open: false, .. });
    let line = rows.iter().rposition(is_line)?;
    let was_there = |row: &Row| {
        let mut before = before.iter().rev();
        before.any(|old| old.row.key() == row.key())
    };
    if was_there(&rows[line]) {
        return None;
    }
    // The answer is what one reads. What stays in sight between it and the line, as a subagent that
    // still waits, is at its place at once.
    let is_answer = |row: &Row| {
        matches!(row, Row::Item(item) | Row::Answer(item)
            if matches!(item.kind, Kind::Assistant { .. }))
    };
    let from = line + 1 + { rows[line + 1..].iter() }.rposition(is_answer)?;
    was_there(&rows[from]).then_some(from)
}

/// How far a row stands under its new place, for one who sees the end of the conversation: what is
/// longer than the window went up by itself as far as it was `scrolled`, and its end stays.
fn stands_under(before: f32, scrolled: f32, now: f32) -> f32 {
    (before - now - scrolled).max(0.0)
}

impl Closing {
    pub(super) fn new(rows: &[Entry], at: usize) -> Self {
        Self {
            from: rows[at].row.key().to_owned(),
            at,
            count: rows.len() - at,
            way: RefCell::default(),
        }
    }

    /// The row has another number now, or is gone.
    pub(super) fn follow(mut self, rows: &[Entry]) -> Option<Self> {
        self.at = { rows.iter() }.rposition(|entry| entry.row.key() == self.from)?;
        Some(self)
    }

    /// Reads the places of the row while the frame in which the turn ended is built. `drawing` is
    /// that frame. Without `moves` it is at its place at once: motion is reduced, nobody looks, or
    /// one has scrolled up and keeps what one reads.
    fn measure(&self, pane: &str, drawing: u64, moves: bool) {
        let mut way = self.way.borrow_mut();
        if way.drawing.is_none() {
            way.drawing = Some(drawing);
            if moves {
                // The window's place only once: read again, each step of a scroll would build the
                // view.
                way.before = { memo::layout_in(pane, &self.from) }
                    .zip(memo::window_layout_in(pane, &self.from))
                    .map(|([_, top, ..], [_, shown, ..])| (top, top - shown));
            }
            return;
        }
        let Some((before, scrolled)) = way.before.filter(|_| way.drawing == Some(drawing)) else {
            return;
        };
        let Some([_, now, ..]) = memo::layout_in(pane, &self.from) else {
            return;
        };
        let by = stands_under(before, scrolled, now);
        if (by - way.by).abs() < f32::EPSILON {
            return;
        }
        way.by = by;
        // No other end has the same: a frame is built three times at most.
        way.version = (way.version + 1).max(drawing.wrapping_mul(4));
        let time = Duration::from_secs_f32(UNFOLD);
        way.moves = (by >= LEAST).then(|| Tween::linear([0.0, by], [0.0; 2], time));
    }
}

impl Main {
    /// To be called once for each time the conversation is built, before its rows are. Another
    /// number whenever a row moves in another way than before.
    pub(crate) fn measure_closing(&self, drawing: u64, still: bool) -> u64 {
        let Some(closing) = &self.work_closes else {
            return 0;
        };
        closing.measure(&self.pane_key(), drawing, !still && !self.navigate.away);
        closing.way.borrow().version
    }

    /// How the row at `index` comes to its place, with the number of that movement.
    pub(crate) fn closing_moves(&self, index: usize) -> Option<(u64, Tween<[f32; 2]>)> {
        let closing = { self.work_closes.as_ref() }
            .filter(|closing| (closing.at..closing.at + closing.count).contains(&index))?;
        let way = closing.way.borrow();
        way.moves.clone().map(|moves| (way.version, moves))
    }
}

#[cfg(test)]
mod tests {
    use super::stands_under;

    #[test]
    fn only_what_the_scrolling_did_not_take_moves() {
        // All of it fits into the window, before and after.
        assert!((stands_under(300.0, 0.0, 200.0) - 100.0).abs() < f32::EPSILON);
        // It fits now, and did not before.
        assert!((stands_under(300.0, 40.0, 200.0) - 60.0).abs() < f32::EPSILON);
        // It is longer than the window: its end stays.
        assert!(stands_under(300.0, 250.0, 200.0).abs() < f32::EPSILON);
        // What comes in its place is higher.
        assert!(stands_under(200.0, 0.0, 210.0).abs() < f32::EPSILON);
    }
}
