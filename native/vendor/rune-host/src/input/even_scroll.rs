//! talia's own code, not Rune's: a glide of the trackpad in even steps.
//!
//! After the fingers have left the trackpad macOS goes on reporting movement, each report a little
//! smaller than the one before, about as often as the screen draws, but not in step with it. Drawn
//! as it arrives, the glide moves by nothing in one frame and by two reports in the next. Here a
//! glide waits a moment, and each frame takes what belongs to its own time, a part of a report
//! where the time falls inside one. Nothing is guessed ahead and nothing is lost: what comes out
//! adds up to what went in, in the same order.
//!
//! The steps of a glide are even, but the times written on them are not (up to 5 ms off), so the
//! times are straightened first. What the fingers do does not come here: it must not wait.

use std::collections::VecDeque;
use std::time::Duration;

use crate::GesturePhase;
use crate::time::Instant;

/// How far behind the moment a frame is drawn its movement is taken from: one report of a glide
/// (120 a second) and what it may come late by. Less, and the newest report is often not there yet.
pub const BEHIND: Duration = Duration::from_millis(14);

/// How often macOS reports a glide on most screens.
const REPORT: Duration = Duration::from_nanos(8_333_333);

/// How much of the difference between the straightened time and the written one each report takes
/// away, so that the two never drift apart.
const PULL: f64 = 0.05;

/// How fast a glide goes until it is [`BEHIND`]: the wait begins little by little, or the page would
/// stand still in the first frames after the fingers have left.
const AT_FIRST: f64 = 0.8;

/// The most reports one is counted as. macOS puts several into one when the app was busy.
const MOST: f64 = 4.0;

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
    /// How far the frames have come, and the time the last one asked for.
    played: Option<(Instant, Instant)>,
    period: Duration,
}

impl<T> Default for EvenScroll<T> {
    fn default() -> Self {
        Self { waiting: VecDeque::new(), newest: None, played: None, period: REPORT }
    }
}

impl<T: Copy + PartialEq> EvenScroll<T> {
    pub fn is_empty(&self) -> bool {
        self.waiting.is_empty()
    }

    /// Whether a screen with this time between two frames can be glided on evenly: macOS's reports
    /// go into it a whole number of times, or it into them. On others the steps would not fit.
    pub fn suits(period: Duration) -> bool {
        let reports = period.as_secs_f64() / REPORT.as_secs_f64();
        let whole = if reports < 1.0 { 1.0 / reports } else { reports };
        (whole - whole.round()).abs() < 0.03
    }

    /// The fingers scroll: whatever glided has ended, also when its end was not told.
    pub fn end(&mut self) {
        self.newest = None;
        self.played = None;
    }

    /// Whether the page glides: more is waiting here, or more is to come.
    pub fn is_gliding(&self) -> bool {
        self.newest.is_some() || !self.is_empty()
    }

    /// `period`: the time between two frames of the screen.
    pub fn push(&mut self, mut movement: Movement<T>, period: Duration) {
        // A slower screen gets a whole number of reports to each of its frames.
        let each = (period.as_secs_f64() / REPORT.as_secs_f64()).round().max(1.0);
        let step = period.div_f64(each);
        if movement.phase == GesturePhase::Began {
            self.end();
        }
        self.period = period;
        let (from, at) = match self.newest {
            Some(newest) => straightened(newest, movement.at, step),
            None => (movement.at.checked_sub(step).unwrap_or(movement.at), movement.at),
        };
        movement.at = at;
        self.newest = (movement.phase != GesturePhase::Ended).then_some(at);
        self.waiting.push_back(Waiting { from, movement });
    }

    /// How far a frame goes that is to show what there was at `until`: that far, or a little further
    /// while the wait has only begun. Once for each frame.
    pub fn frame(&mut self, until: Instant) -> Instant {
        let (Some(first), Some(last)) = (self.waiting.front(), self.waiting.back()) else {
            return until;
        };
        let (played, asked) = self.played.unwrap_or_else(|| (first.from, until.checked_sub(self.period).unwrap_or(until)));
        let gone = until.saturating_duration_since(asked).mul_f64(AT_FIRST);
        let to = until.max((played + gone).min(last.movement.at));
        self.played = Some((to, until));
        to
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

/// From when to when the movement of a report goes that was written at `written`, after one that
/// went until `newest`.
fn straightened(newest: Instant, written: Instant, step: Duration) -> (Instant, Instant) {
    let since = written.saturating_duration_since(newest);
    let reports = (since.as_secs_f64() / step.as_secs_f64()).round().max(1.0);
    if reports > MOST {
        // The glide stood still or the app did: it goes on from here.
        return (written.checked_sub(step).unwrap_or(written), written);
    }
    let expected = newest + step.mul_f64(reports);
    let at = if written >= expected {
        expected + (written - expected).mul_f64(PULL)
    } else {
        expected - (expected - written).min(step).mul_f64(PULL)
    };
    // Never far ahead of what is written, however often the reports come.
    (newest, at.min(written + step).max(newest))
}
