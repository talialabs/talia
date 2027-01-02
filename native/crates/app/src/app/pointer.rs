//! Where the pointer is and what its last press was: a selection says nothing of what made it.

/// How far apart two presses of a double click may be, on each axis.
const NEAR: f32 = 5.0;

#[derive(Default)]
pub(crate) struct Pointer {
    /// In the window.
    at: [f32; 2],
    /// When the last press was, by the window's clock, and where.
    press: Option<(f64, [f32; 2])>,
    /// Its place in a run of clicks: 2 for the second of a double click.
    clicks: u32,
    finger: bool,
    /// The press goes on and selects.
    selecting: bool,
    /// The button was not let go. Nothing tells of a finger that is taken away: it is never down.
    down: bool,
}

/// After so many seconds a press that nobody saw the end of is over: Rune tells of it by a move
/// without a button, but not when the system lost the release.
const HELD: f64 = 30.0;

impl Pointer {
    pub(crate) fn moved(&mut self, at: [f32; 2]) {
        self.at = at;
    }

    /// Whether it was held until now.
    pub(crate) fn up(&mut self) -> bool {
        std::mem::take(&mut self.down)
    }

    pub(crate) fn is_down(&self, clock: f64) -> bool {
        self.down && { self.press }.is_some_and(|(since, _)| clock - since < HELD)
    }

    /// `interval`: the longest time between the presses of a double click.
    pub(crate) fn pressed(&mut self, at: [f32; 2], clock: f64, interval: f64, finger: bool) {
        let follows = self.press.is_some_and(|(then, [x, y])| {
            clock - then <= interval && (x - at[0]).abs() <= NEAR && (y - at[1]).abs() <= NEAR
        });
        self.clicks = if follows { self.clicks + 1 } else { 1 };
        self.press = Some((clock, at));
        self.down = !finger;
        self.at = at;
        self.finger = finger;
        self.selecting = false;
    }

    pub(crate) fn selects(&mut self) {
        self.selecting = true;
    }

    /// The selection is made. Where the pointer let go, if it was dragged: not after a double
    /// click, from the keyboard, or under a finger, which would hide what is put there.
    pub(crate) fn let_go(&mut self) -> Option<[f32; 2]> {
        let dragged = std::mem::take(&mut self.selecting) && self.clicks == 1 && !self.finger;
        dragged.then_some(self.at)
    }
}

#[cfg(test)]
mod tests {
    use super::Pointer;

    #[test]
    fn only_a_single_press_that_selects_lets_go_somewhere() {
        let mut pointer = Pointer::default();
        assert_eq!(pointer.let_go(), None, "from the keyboard");
        pointer.pressed([10.0, 10.0], 1.0, 0.5, false);
        pointer.selects();
        pointer.moved([90.0, 12.0]);
        assert_eq!(pointer.let_go(), Some([90.0, 12.0]));
        assert_eq!(pointer.let_go(), None, "once");
        // A double click, and one that is too late or too far away for it.
        pointer.pressed([10.0, 10.0], 2.0, 0.5, false);
        pointer.pressed([12.0, 10.0], 2.3, 0.5, false);
        pointer.selects();
        assert_eq!(pointer.let_go(), None);
        for (at, clock) in [([12.0, 10.0], 3.0), ([40.0, 10.0], 3.1)] {
            pointer.pressed(at, clock, 0.5, false);
            pointer.selects();
            assert_eq!(pointer.let_go(), Some(at));
        }
        pointer.pressed([10.0, 10.0], 9.0, 0.5, true);
        pointer.selects();
        assert_eq!(pointer.let_go(), None, "under a finger");
    }
}
