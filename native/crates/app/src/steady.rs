//! A press that nobody meant for the button under it: the second of two quick presses at one place,
//! where the first closed a list and what was above it glides to where the pointer is. The web's
//! lists float, so nothing moves under a pointer there.

/// How far apart two presses at one place are, in points of the window.
const NEAR: f32 = 8.0;

/// What a list closes and a card glides in, in seconds. A double click may take longer than that,
/// as the system says it.
const GLIDE: f64 = 0.7;

/// The last presses of the pointer in the window.
#[derive(Debug, Default)]
pub struct Presses {
    /// The last one that was not part of another. Those that are do not make its time longer:
    /// who presses Stop again and again is heard as soon as the time is over.
    first: Option<(f64, [f32; 2])>,
    again: bool,
}

impl Presses {
    /// The pointer goes down at `place`; `double` is the system's time of a double click.
    pub(crate) fn down(&mut self, place: [f32; 2], now: f64, double: f64) {
        self.again = self.first.is_some_and(|(then, was)| {
            let near = |one: usize| (place[one] - was[one]).abs() <= NEAR;
            now - then <= double.max(GLIDE) && near(0) && near(1)
        });
        if !self.again {
            self.first = Some((now, place));
        }
    }

    /// Whether the press that goes on follows another one so closely that it is part of it.
    pub(crate) fn again(&self) -> bool {
        self.again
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
}
