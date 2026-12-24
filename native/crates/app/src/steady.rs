//! A press that nobody meant for the button under it: the second of two quick presses at one place,
//! where the first closed a list and what was above it glides to where the pointer is. The web's
//! lists float, so nothing moves under a pointer there.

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

/// The last presses of the pointer in the window.
#[derive(Debug, Default)]
pub struct Presses {
    /// The last one that was not part of another. Those that are do not make its time longer:
    /// who presses Stop again and again is heard as soon as the time is over.
    first: Option<(f64, [f32; 2])>,
    again: bool,
    /// The last one of all.
    last: Option<(f64, [f32; 2])>,
    follows: bool,
}

impl Presses {
    /// The pointer goes down at `place`; `double` is the system's time of a double click.
    pub(crate) fn down(&mut self, place: [f32; 2], now: f64, double: f64) {
        let after = |one: Option<(f64, [f32; 2])>, time: f64| {
            one.is_some_and(|(then, was)| {
                let near = |one: usize| (place[one] - was[one]).abs() <= NEAR;
                now - then <= time && near(0) && near(1)
            })
        };
        self.again = after(self.first, double.max(GLIDE));
        self.follows = after(self.last, double.clamp(GLIDE, REST));
        if !self.again {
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
}
