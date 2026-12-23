//! When a viewer's live pictures are to be small: while the page moves. The
//! counting of `attachViewer` in upstream's `preview/ServerBrowser.ts`.

use std::collections::VecDeque;
use std::time::Duration;

/// This many pictures within [`WINDOW`] is motion.
const FRAMES: usize = 4;
const WINDOW: Duration = Duration::from_millis(300);
/// A scroll holds motion this long past its last wheel.
const SCROLL_HOLD: Duration = Duration::from_millis(200);
/// Of its size a picture keeps this much during motion.
const SCALE: f64 = 0.5;
/// The most JPEG quality during motion.
const QUALITY: u32 = 50;

#[derive(Default)]
pub(super) struct Motion {
    active: bool,
    recent: VecDeque<Duration>,
    scrolled: Option<Duration>,
}

impl Motion {
    pub(super) fn active(&self) -> bool {
        self.active
    }

    pub(super) fn scrolled(&mut self, now: Duration) {
        self.scrolled = Some(now);
    }

    /// A live picture that is not the one before. Whether motion began or
    /// ended with it, so that the screencast is to change its size.
    pub(super) fn arrived(&mut self, now: Duration) -> bool {
        self.recent.push_back(now);
        let from = now.saturating_sub(WINDOW);
        while self.recent.front().is_some_and(|at| *at < from) {
            self.recent.pop_front();
        }
        let scrolling = self
            .scrolled
            .is_some_and(|at| now.saturating_sub(at) <= SCROLL_HOLD);
        if !self.active && self.recent.len() >= FRAMES {
            self.active = true;
            true
        } else if self.active && self.recent.len() <= 2 && !scrolling {
            self.stop();
            true
        } else {
            false
        }
    }

    /// The page rests, or nobody is looking.
    pub(super) fn stop(&mut self) {
        self.active = false;
        self.recent.clear();
    }

    /// The `quality`, `maxWidth` and `maxHeight` of the screencast now.
    pub(super) fn cast_size(&self, quality: u32, max: (u32, u32)) -> (u32, u32, u32) {
        if !self.active {
            return (quality, max.0, max.1);
        }
        // Rounds a half up, as `Math.round` does.
        let scaled = |side: u32| ((f64::from(side) * SCALE).round() as u32).max(1);
        (quality.min(QUALITY), scaled(max.0), scaled(max.1))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const AT: fn(u64) -> Duration = Duration::from_millis;

    /// Upstream's "downscales sustained non-scroll high-FPS motion and restores
    /// crisp quality on settle" (`ServerBrowser.test.ts`): its timings and the
    /// parameters it expects.
    #[test]
    fn four_quick_pictures_are_motion() {
        let mut motion = Motion::default();
        assert_eq!(motion.cast_size(70, (1280, 800)), (70, 1280, 800));
        let changed: Vec<bool> = [0, 33, 66, 99]
            .map(|at| motion.arrived(AT(at)))
            .into_iter()
            .collect();
        assert_eq!(changed, [false, false, false, true]);
        assert_eq!(motion.cast_size(70, (1280, 800)), (50, 640, 400));
        motion.stop();
        assert_eq!(motion.cast_size(70, (1280, 800)), (70, 1280, 800));
    }

    /// Upstream's "pushes a crisp still when motion exits on slowdown and the
    /// page goes idle".
    #[test]
    fn slowing_down_ends_it() {
        let mut motion = Motion::default();
        for at in [0, 35, 70, 260] {
            motion.arrived(AT(at));
        }
        assert!(motion.active());
        assert!(motion.arrived(AT(450)));
        assert!(!motion.active());
    }

    #[test]
    fn a_scroll_holds_it() {
        let mut motion = Motion::default();
        for at in [0, 35, 70, 105] {
            motion.arrived(AT(at));
        }
        motion.scrolled(AT(400));
        assert!(!motion.arrived(AT(500)));
        assert!(motion.active());
        assert!(motion.arrived(AT(900)));
        assert!(!motion.active());
    }
}
