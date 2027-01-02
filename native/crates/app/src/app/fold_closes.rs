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
use crate::thread;

/// Less than this is not seen.
const LEAST: f32 = 1.0;

/// The rows that go up in one pane, from the last turn that ended in it on. They share one movement,
/// so that a row that comes meanwhile is as far from its place as those over it, and none that comes
/// later moves.
pub(crate) struct Closing {
    /// The answer, by the key of its row and its number.
    from: String,
    at: usize,
    way: RefCell<Way>,
}

#[derive(Default)]
struct Way {
    /// The drawing it is measured in; in a later one a place that changed has another cause.
    drawing: Option<u64>,
    before: Option<Spot>,
    /// The end of the conversation was in sight.
    follows: bool,
    /// How far the conversation is scrolled after the end, as it was read the one time.
    after: Option<f32>,
    moves: Option<Tween<[f32; 2]>>,
    by: f32,
    /// Another one whenever `moves` is.
    version: u64,
}

/// Where the row lies.
#[derive(Clone, Copy, Debug)]
struct Spot {
    /// In the conversation.
    top: f32,
    /// How far that is scrolled.
    scrolled: f32,
    /// And how far it can be.
    most: f32,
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

impl Spot {
    /// The window's place is read too, and while the last view has read that, a step of a scroll
    /// builds the view.
    fn read(pane: &str, row: &str) -> Option<Self> {
        let scroll = memo::layout_in(pane, thread::SCROLL);
        let end = memo::layout_in(pane, thread::END);
        let [_, top, ..] = memo::layout_in(pane, row)?;
        let [_, shown, ..] = memo::window_layout_in(pane, row)?;
        let ([_, above, _, height], [_, last, _, room]) = (scroll?, end?);
        Some(Self {
            top,
            scrolled: top - shown,
            most: (last + room - above - height).max(0.0),
        })
    }

    /// How far the row stands under its new place, `now` in the conversation, when that is scrolled
    /// by `after`.
    fn stands_under(self, now: f32, after: f32) -> f32 {
        let higher = (self.top - now).max(0.0);
        (higher - (self.scrolled - after)).clamp(0.0, higher)
    }
}

impl Closing {
    pub(super) fn new(rows: &[Entry], at: usize) -> Self {
        Self {
            from: rows[at].row.key().to_owned(),
            at,
            way: RefCell::default(),
        }
    }

    /// The row has another number now, or is gone.
    pub(super) fn follow(mut self, rows: &[Entry]) -> Option<Self> {
        self.at = { rows.iter() }.rposition(|entry| entry.row.key() == self.from)?;
        Some(self)
    }

    /// Reads the places of the row while the frame in which the turn ended is built. `drawing` is
    /// that frame. `follows` is who sees the end of the conversation: what is longer than the window
    /// goes up by itself as far as it was scrolled, and its end stays. For one who has scrolled up
    /// Rune holds the first row in sight, and where that lies over the work, or the scroll ends
    /// before, the answer moves for them too. Without `moves` it is at its place at once: motion is
    /// reduced, or nobody can see it.
    fn measure(&self, pane: &str, drawing: u64, follows: bool, moves: bool) {
        let mut way = self.way.borrow_mut();
        if way.drawing.is_none() {
            (way.drawing, way.follows) = (Some(drawing), follows);
            if moves {
                way.before = Spot::read(pane, &self.from);
            }
            return;
        }
        let Some(before) = way.before.filter(|_| way.drawing == Some(drawing)) else {
            return;
        };
        let Some([_, now, ..]) = memo::layout_in(pane, &self.from) else {
            return;
        };
        let after = match way.after {
            _ if way.follows => (before.scrolled - (before.top - now)).max(0.0),
            Some(after) => after,
            // Read once: a step of a scroll may still be in the same drawing. The end, if it is over
            // this, pulls the scroll along only after the view is built.
            None => {
                let Some(spot) = Spot::read(pane, &self.from) else {
                    return;
                };
                *way.after.insert(spot.scrolled.min(spot.most))
            }
        };
        let by = before.stands_under(now, after);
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
        // What glides to its end is not there yet: it stands where it was, and comes after.
        let at_end = !self.navigate.away && !self.glides_to_end();
        closing.measure(&self.pane_key(), drawing, at_end, !still);
        closing.way.borrow().version
    }

    /// How the row at `index` comes to its place, with the number of that movement.
    pub(crate) fn closing_moves(&self, index: usize) -> Option<(u64, Tween<[f32; 2]>)> {
        let closing = { self.work_closes.as_ref() }.filter(|closing| index >= closing.at)?;
        let way = closing.way.borrow();
        way.moves.clone().map(|moves| (way.version, moves))
    }
}

#[cfg(test)]
mod tests {
    use super::Spot;

    /// The row goes from 300 to 200 in the conversation.
    fn stands_under(scrolled: f32, after: f32) -> f32 {
        let before = Spot {
            top: 300.0,
            scrolled,
            most: 1_000.0,
        };
        before.stands_under(200.0, after)
    }

    #[test]
    fn only_what_the_scrolling_did_not_take_moves() {
        let is = |by: f32, want: f32| assert!((by - want).abs() < f32::EPSILON, "{by}");
        // All of it fits into the window, before and after.
        is(stands_under(0.0, 0.0), 100.0);
        // The scroll was shorter than what went.
        is(stands_under(40.0, 0.0), 60.0);
        // It took all of it.
        is(stands_under(250.0, 150.0), 0.0);
        // What is held lies over the work.
        is(stands_under(250.0, 250.0), 100.0);
        // Nothing is further than the work was high.
        is(stands_under(250.0, 400.0), 100.0);
    }
}
