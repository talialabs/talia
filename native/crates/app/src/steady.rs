//! A press that nobody meant for the button under it: the second of two quick presses at one place,
//! where the first closed a list and what was above it glides to where the pointer is. The web's
//! lists float, so nothing moves under a pointer there.
//!
//! And a single press on a button that answers, when that button has just come to where the pointer
//! rests: it was meant for what was there before. The web app has no such guard.

use std::collections::HashMap;

use talia_native_client::time::Millis;

/// How far apart two presses at one place are, in points of the window.
const NEAR: f32 = 8.0;

/// What a list closes and a card glides in, in seconds. A double click may take longer than that,
/// as the system says it.
const GLIDE: f64 = 0.7;

/// What came up by itself, under a resting pointer or a hand on its way, takes no press for this
/// long.
pub(crate) const SHOWN_FOR: Millis = 700;

/// The longest rest an answer needs after the last press, in seconds. The system's double click
/// can be set to several, and then the button of an impatient hand would seem dead.
const REST: f64 = 1.0;

/// How long a button that answers has to be there before a pointer that rests on it presses it.
const STANDS: f64 = 0.5;

/// A hand that rests moves the pointer less than this, in points of the window.
const STILL: f32 = 3.0;

/// The last presses of the pointer in the window.
#[derive(Debug, Default)]
pub struct Presses {
    /// Where the pointer is.
    at: Option<[f32; 2]>,
    /// The buttons that answer, by name, and where the layout has them.
    buttons: HashMap<String, [f32; 4]>,
    /// Where the pointer rested when one of them came to it, and until when it is not pressed.
    came: Option<([f32; 2], f64)>,
    early: bool,
    /// The last one that was not part of another. Those that are do not make its time longer:
    /// who presses Stop again and again is heard as soon as the time is over.
    first: Option<(f64, [f32; 2])>,
    again: bool,
    /// The last one of all.
    last: Option<(f64, [f32; 2])>,
    follows: bool,
}

impl Presses {
    /// The pointer is at `place`. Who moves it onto a button means that button.
    pub(crate) fn moved(&mut self, place: [f32; 2]) {
        self.at = Some(place);
        self.came = self.came.filter(|(was, _)| {
            let rests = |one: usize| (place[one] - was[one]).abs() <= STILL;
            rests(0) && rests(1)
        });
    }

    /// The layout has the button `name` at `rect`. It glides there, so a pointer that it passes on
    /// the way counts too, but not one that was on it before.
    pub(crate) fn lies(&mut self, name: &str, rect: [f32; 4], now: f64) {
        let was = self.buttons.insert(name.to_owned(), rect);
        let Some(at) = self.at else {
            return;
        };
        let (passed, wait) = match was {
            Some(was) if holds(was, at) => return,
            Some(was) => (around(was, rect), GLIDE),
            None => (rect, STANDS),
        };
        if holds(passed, at) {
            self.came = Some((at, now + wait));
        }
    }

    pub(crate) fn gone(&mut self, name: &str) {
        self.buttons.remove(name);
    }

    /// Whether the press that goes on began on a button that had only just come to the pointer.
    pub(crate) fn early(&self) -> bool {
        self.early
    }

    /// The pointer goes down at `place`; `double` is the system's time of a double click.
    pub(crate) fn down(&mut self, place: [f32; 2], now: f64, double: f64) {
        self.moved(place);
        self.early = self.came.is_some_and(|(_, until)| now < until);
        let after = |one: Option<(f64, [f32; 2])>, time: f64| {
            one.is_some_and(|(then, was)| {
                let near = |one: usize| (place[one] - was[one]).abs() <= NEAR;
                now - then <= time && near(0) && near(1)
            })
        };
        self.again = after(self.first, double.max(GLIDE));
        self.follows = after(self.last, double.clamp(GLIDE, REST));
        // One that is not heard makes no later one the second of two.
        if !self.again && !self.early {
            self.first = Some((now, place));
        }
        self.last = Some((now, place));
    }

    /// Whether the press that goes on follows another one so closely that it is part of it.
    pub(crate) fn again(&self) -> bool {
        self.again
    }

    /// Whether it belongs to a row of quick presses at one place, however long that goes on. Who
    /// presses "Approve" again and again has seen only the first request: the next one comes up to
    /// the same place.
    pub(crate) fn follows(&self) -> bool {
        self.follows
    }
}

fn holds([x, y, width, height]: [f32; 4], [across, down]: [f32; 2]) -> bool {
    (x..=x + width).contains(&across) && (y..=y + height).contains(&down)
}

/// What both lie in.
fn around(one: [f32; 4], other: [f32; 4]) -> [f32; 4] {
    let (x, y) = (one[0].min(other[0]), one[1].min(other[1]));
    let right = (one[0] + one[2]).max(other[0] + other[2]);
    let bottom = (one[1] + one[3]).max(other[1] + other[3]);
    [x, y, right - x, bottom - y]
}

#[cfg(test)]
mod tests {
    use super::*;

    const DOUBLE: f64 = 0.5;

    #[test]
    fn the_second_press_at_one_place_is_part_of_the_first() {
        let mut presses = Presses::default();
        presses.down([100.0, 40.0], 1.0, DOUBLE);
        assert!(!presses.again());
        presses.down([103.0, 38.0], 1.3, DOUBLE);
        assert!(presses.again());
        // And so is the third, but they do not go on for ever.
        presses.down([103.0, 38.0], 1.6, DOUBLE);
        assert!(presses.again());
        presses.down([103.0, 38.0], 1.9, DOUBLE);
        assert!(!presses.again(), "later");
        presses.down([103.0, 60.0], 2.8, DOUBLE);
        assert!(!presses.again(), "elsewhere");
        // Where the system waits longer for a double click.
        presses.down([103.0, 60.0], 3.7, 1.0);
        assert!(presses.again());
    }

    #[test]
    fn a_row_of_presses_goes_on_until_the_hand_rests() {
        let mut presses = Presses::default();
        for (at, now) in [1.0, 1.25, 1.5, 1.75, 2.0].into_iter().enumerate() {
            presses.down([100.0, 40.0], now, DOUBLE);
            assert_eq!(presses.follows(), at > 0, "{now}");
        }
        presses.down([100.0, 40.0], 2.8, DOUBLE);
        assert!(!presses.follows(), "after a rest");
        presses.down([100.0, 60.0], 2.9, DOUBLE);
        assert!(!presses.follows(), "elsewhere");
        // The slowest double click a system can be set to.
        presses.down([100.0, 60.0], 4.0, 5.0);
        assert!(!presses.follows() && presses.again());
    }

    const BUTTON: [f32; 4] = [100.0, 40.0, 80.0, 30.0];

    /// The pointer rests at 120, 50 and `BUTTON` comes there at second 1.
    fn comes(from: Option<[f32; 4]>) -> Presses {
        let mut presses = Presses::default();
        presses.moved([120.0, 50.0]);
        if let Some(from) = from {
            presses.lies("approve", from, 0.0);
        }
        presses.lies("approve", BUTTON, 1.0);
        presses
    }

    fn early(presses: &mut Presses, place: [f32; 2], now: f64) -> bool {
        presses.down(place, now, DOUBLE);
        presses.early()
    }

    #[test]
    fn a_button_that_came_to_a_resting_pointer_waits_for_a_moment() {
        let above = [100.0, 0.0, 80.0, 30.0];
        for (from, until) in [(None, 1.5), (Some(above), 1.7)] {
            assert!(early(&mut comes(from), [120.0, 50.0], until - 0.1));
            assert!(early(&mut comes(from), [122.0, 49.0], until - 0.1), "rests");
            assert!(!early(&mut comes(from), [120.0, 50.0], until + 0.1));
            assert!(!early(&mut comes(from), [126.0, 50.0], 1.1), "moved");
        }
        // Moved away and back.
        let mut presses = comes(None);
        presses.moved([120.0, 90.0]);
        assert!(!early(&mut presses, [120.0, 50.0], 1.1));
        // The press that is not heard does not make the next one the second of two.
        let mut presses = comes(None);
        assert!(early(&mut presses, [120.0, 50.0], 1.4));
        assert!(!early(&mut presses, [120.0, 50.0], 1.6));
        assert!(!presses.again());
    }

    #[test]
    fn a_button_that_glides_past_the_pointer_waits_and_one_that_was_there_does_not() {
        let mut presses = Presses::default();
        presses.moved([120.0, 50.0]);
        presses.lies("approve", [100.0, 0.0, 80.0, 30.0], 0.0);
        presses.lies("approve", [100.0, 90.0, 80.0, 30.0], 1.0);
        assert!(early(&mut presses, [120.0, 50.0], 1.2));
        // It grows under the pointer.
        let mut presses = Presses::default();
        presses.lies("approve", BUTTON, 0.0);
        presses.moved([120.0, 50.0]);
        presses.lies("approve", [90.0, 40.0, 90.0, 30.0], 1.0);
        assert!(!early(&mut presses, [120.0, 50.0], 1.1));
        // Another one comes in its place.
        presses.gone("approve");
        presses.lies("decline", BUTTON, 2.0);
        assert!(early(&mut presses, [120.0, 50.0], 2.1));
    }
}
