//! talia's own code, not Rune's: trackpad movement in even steps.
//!
//! macOS reports a trackpad about as often as the screen draws, but not in step with it. Drawn as
//! it arrives, an even glide moves by nothing in one frame and by two reports in the next. Here
//! the movement waits a moment, and each frame takes what belongs to its own time, a part of a
//! report where the time falls inside one. Nothing is guessed ahead and nothing is lost: what
//! comes out adds up to what went in, in the same order.

use std::collections::VecDeque;
use std::time::Duration;

use crate::GesturePhase;
use crate::time::Instant;

/// How far behind the moment a frame is drawn its movement is taken from: one report of the
/// trackpad (120 a second) and what it needs to reach the app. Less, and the newest report is
/// often not there yet; more only makes the scroll later.
pub const BEHIND: Duration = Duration::from_millis(10);

/// The longest time one report's movement is spread over. The first one after a rest covers no more.
const LONGEST: Duration = Duration::from_micros(16_667);

/// One report of the trackpad, or a frame's part of some. `T` is what has to stay as it was
/// (modifier keys, kind of device).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Movement<T> {
    pub at: Instant,
    pub x: f64,
    pub y: f64,
    pub phase: GesturePhase,
    pub cancelled: bool,
    pub with: T,
}

#[derive(Clone, Copy, Debug)]
struct Waiting<T> {
    /// Its movement goes from here to `movement.at`.
    from: Instant,
    movement: Movement<T>,
}

/// The movement that no frame has taken yet.
#[derive(Debug)]
pub struct EvenScroll<T> {
    waiting: VecDeque<Waiting<T>>,
    newest: Option<Instant>,
}

impl<T> Default for EvenScroll<T> {
    fn default() -> Self {
        Self { waiting: VecDeque::new(), newest: None }
    }
}

impl<T: Copy + PartialEq> EvenScroll<T> {
    pub fn is_empty(&self) -> bool {
        self.waiting.is_empty()
    }

    pub fn push(&mut self, mut movement: Movement<T>) {
        let earliest = movement.at.checked_sub(LONGEST).unwrap_or(movement.at);
        let from = match self.newest {
            Some(newest) => {
                movement.at = movement.at.max(newest);
                newest.max(earliest)
            }
            None => earliest,
        };
        self.newest = Some(movement.at);
        self.waiting.push_back(Waiting { from, movement });
    }

    /// The next piece of what happened up to `until`, or of everything without it; call again
    /// until there is none. A gesture's beginning and end each come alone, in their place.
    pub fn take(&mut self, until: Option<Instant>) -> Option<Movement<T>> {
        let mut taken = self.take_one(until)?;
        while taken.phase == GesturePhase::Moved
            && self.waiting.front().is_some_and(|next| {
                next.movement.phase == GesturePhase::Moved && next.movement.with == taken.with
            })
            && let Some(more) = self.take_one(until)
        {
            taken.at = more.at;
            taken.x += more.x;
            taken.y += more.y;
        }
        Some(taken)
    }

    fn take_one(&mut self, until: Option<Instant>) -> Option<Movement<T>> {
        let first = self.waiting.front_mut()?;
        let Some(until) = until.filter(|until| *until < first.movement.at) else {
            return self.waiting.pop_front().map(|whole| whole.movement);
        };
        if until <= first.from {
            return None;
        }
        let part = (until - first.from).as_secs_f64() / (first.movement.at - first.from).as_secs_f64();
        let mut taken = first.movement;
        taken.at = until;
        taken.x *= part;
        taken.y *= part;
        first.from = until;
        first.movement.x -= taken.x;
        first.movement.y -= taken.y;
        match taken.phase {
            // It has begun; the rest of the report is movement.
            GesturePhase::Began => first.movement.phase = GesturePhase::Moved,
            // It ends when the whole report has gone out.
            GesturePhase::Ended => {
                taken.phase = GesturePhase::Moved;
                taken.cancelled = false;
            }
            GesturePhase::Moved => {}
        }
        Some(taken)
    }
}
