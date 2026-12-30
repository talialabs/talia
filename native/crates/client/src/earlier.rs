//! When the page of earlier messages is asked for by itself: ahead of a reader who scrolls up, the
//! further ahead the faster they go. After the web app's `state/threadHistoryAutoLoad.ts`, with two
//! wanted differences, since at 7,000 points a second its rule was a quarter of a second late: how
//! far ahead goes by how long the last page took and not by 0.6 s and 2,400 points at most, and rows
//! that turn out higher or lower than was thought do not make the reader count as standing still.

use crate::time::Millis;

/// What is asked for ahead of the reader, in heights of the conversation and in points.
const AHEAD: (f32, f32) = (1.25, 700.0);
/// Never more than this, however fast the scroll and slow the line: what is loaded for nobody stays
/// below that and one page.
const AHEAD_MOST: (f32, f32) = (3.0, 12_000.0);
/// So much of a short conversation at most, or its end would be ahead of its start.
const AHEAD_PART: f32 = 0.65;
/// How long a page is taken to need until one has come.
const ANSWER: Millis = 1_000;
/// The next one may take half as long again as the last. The least is the web app's.
const ANSWER_WITHIN: (Millis, Millis) = (600, 2_000);
const FASTEST: f32 = 8_000.0;
/// A pause after which a scroll starts anew.
const PAUSE: Millis = 400;
/// This near to the top after a page has come, the next one is asked for too.
const STILL_NEAR: (f32, f32) = (0.75, 500.0);
/// How many pages come so for one scroll.
const MOST_IN_A_ROW: u32 = 4;
/// An ask that began no load in this time is lost.
const LOST: Millis = 1_500;

/// Where the conversation is scrolled to, along its height.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Place {
    pub offset: f32,
    pub max: f32,
    pub height: f32,
    pub now: Millis,
}

#[derive(Debug)]
struct Seen {
    place: Place,
    /// Points a second, downwards.
    speed: f32,
    /// When the reader last moved it.
    by_hand: Option<Millis>,
    first: String,
}

/// One conversation's scrolling, for the pages before it.
#[derive(Debug, Default)]
pub struct Earlier {
    seen: Option<Seen>,
    /// The first item when a page was last asked for.
    asked: Option<String>,
    /// When that was, until the page is on its way.
    since: Option<Millis>,
    /// When it was asked for, until it is there.
    at: Option<Millis>,
    /// How long the last page took.
    took: Option<Millis>,
    in_a_row: u32,
    /// The reader has not turned back since then, and the page has not been seen to come.
    goes_on: bool,
}

/// How far from the top a page is asked for (`resolveThreadHistoryPrefetchDistance`), when it is
/// there `answer` later.
fn ahead(height: f32, speed: f32, max: f32, answer: Millis) -> f32 {
    let mut base = (height * AHEAD.0).max(AHEAD.1);
    if max > 0.0 {
        base = base.min(max * AHEAD_PART);
    }
    let most = (height * AHEAD_MOST.0).max(AHEAD_MOST.1);
    #[expect(clippy::cast_precision_loss, reason = "at most ANSWER_WITHIN")]
    let seconds = answer as f32 / 1_000.0;
    (base + speed.clamp(0.0, FASTEST) * seconds).min(most)
}

impl Earlier {
    /// The conversation stands at `place`, moved there by the reader or not. `first` is the first
    /// item that is loaded, and `more` whether there is a page before it and none on its way. True
    /// when that is to be asked for now.
    pub fn scrolled(&mut self, place: Place, by_hand: bool, first: &str, more: bool) -> bool {
        let before = self.seen.take();
        let mut speed = 0.0;
        let mut moved = 0.0;
        let mut hand = by_hand.then_some(place.now);
        if let Some(before) = before {
            let took = place.now - before.place.now;
            let without_pause = (0..=PAUSE).contains(&took);
            // Where a page came in or a row got its height, the place moves by that too: the reader
            // goes on as fast as before. What else moves it does not keep an old speed.
            if { before.by_hand }.is_some_and(|at| (0..=PAUSE).contains(&(place.now - at))) {
                speed = before.speed;
            }
            hand = hand.or(before.by_hand);
            if before.first != first {
                // Also after a pause: nothing tells of a reader who waits at the top.
                if self.asked.as_ref() == Some(&before.first) {
                    self.took = self.at.map(|at| place.now - at).or(self.took);
                }
            } else if by_hand {
                moved = place.offset - before.place.offset;
                let grown = (place.max + place.height) - (before.place.max + before.place.height);
                if without_pause && took > 0 && grown.abs() <= 2.0 {
                    #[expect(clippy::cast_precision_loss, reason = "at most PAUSE")]
                    let now = moved / took.max(8) as f32 * 1_000.0;
                    speed = speed * 0.6 + now.clamp(-FASTEST, FASTEST) * 0.4;
                }
            }
        }
        if self.asked.as_deref() != Some(first) {
            self.at = None;
        }
        self.seen = Some(Seen {
            place,
            speed,
            by_hand: hand,
            first: first.to_owned(),
        });
        if moved > 1.0 {
            self.goes_on = false;
        }
        if !more {
            return false;
        }
        let came = { self.asked.as_ref() }.is_some_and(|asked| asked != first);
        if came && std::mem::take(&mut self.goes_on) {
            let near = (place.height * STILL_NEAR.0).max(STILL_NEAR.1);
            if self.in_a_row < MOST_IN_A_ROW && place.offset <= near {
                let in_a_row = self.in_a_row + 1;
                return self.ask(first, place.now, in_a_row);
            }
        }
        moved < -1.0
            && place.offset <= ahead(place.height, -speed, place.max, self.answer())
            && self.ask(first, place.now, 1)
    }

    /// The first row is in sight, however it came there. No scroll goes on after that page.
    pub fn at_top(&mut self, first: &str, now: Millis) -> bool {
        let asks = self.ask(first, now, 1);
        self.goes_on &= !asks;
        asks
    }

    /// The first row is in sight and its list asks by itself: after this page the reader goes on.
    pub fn arrived(&mut self) {
        self.goes_on = false;
    }

    /// The page asked for is on its way: once there is one before it, that is another.
    pub fn loading(&mut self) {
        self.since = None;
    }

    /// The page asked for does not come: it failed, or its stream starts again. When there is one
    /// after all says nothing of how long the next one takes.
    pub fn forget_ask(&mut self) {
        self.at = None;
    }

    /// How long the next page is taken to need.
    fn answer(&self) -> Millis {
        let (least, most) = ANSWER_WITHIN;
        { self.took }.map_or(ANSWER, |took| (took + took / 2).clamp(least, most))
    }

    fn ask(&mut self, first: &str, now: Millis, in_a_row: u32) -> bool {
        let waits = self.asked.as_deref() == Some(first) && { self.since }
            .is_some_and(|since| (0..LOST).contains(&(now - since)));
        if waits {
            return false;
        }
        self.asked = Some(first.to_owned());
        self.since = Some(now);
        self.at = Some(now);
        self.in_a_row = in_a_row;
        self.goes_on = true;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(offset: f32, now: Millis) -> Place {
        Place {
            offset,
            max: 10_000.0,
            height: 600.0,
            now,
        }
    }

    #[test]
    fn a_page_is_asked_for_ahead_and_the_further_the_faster() {
        // `resolveThreadHistoryPrefetchDistance` of the web app.
        assert!((ahead(600.0, 0.0, 10_000.0, 600) - 750.0).abs() < 0.1);
        assert!((ahead(400.0, 0.0, 10_000.0, 2_000) - 700.0).abs() < 0.1);
        assert!((ahead(600.0, 0.0, 1_000.0, 600) - 650.0).abs() < 0.1);
        assert!((ahead(600.0, 1_000.0, 10_000.0, 600) - 1_350.0).abs() < 0.1);
        // Not the web app's any more: it stops at 2,400.
        assert!((ahead(600.0, 9_000.0, 10_000.0, 600) - 5_550.0).abs() < 0.1);
        assert!((ahead(600.0, 9_000.0, 10_000.0, 2_000) - 12_000.0).abs() < 0.1);

        let mut slow = Earlier::default();
        assert!(!slow.scrolled(at(1_000.0, 0), false, "a", true));
        assert!(!slow.scrolled(at(900.0, 1_000), true, "a", true));
        assert!(slow.scrolled(at(740.0, 2_000), true, "a", true));
        let mut fast = Earlier::default();
        assert!(!fast.scrolled(at(3_000.0, 0), true, "a", true));
        assert!(fast.scrolled(at(2_000.0, 100), true, "a", true));
        // Not on the way down, not by itself, and not where there is nothing before.
        let mut other = Earlier::default();
        assert!(!other.scrolled(at(300.0, 0), false, "a", true));
        assert!(!other.scrolled(at(400.0, 1_000), true, "a", true));
        assert!(!other.scrolled(at(100.0, 2_000), false, "a", true));
        assert!(!other.scrolled(at(50.0, 3_000), true, "a", false));
    }

    #[test]
    fn one_page_is_asked_for_at_a_time_and_small_ones_are_followed() {
        let mut earlier = Earlier::default();
        assert!(!earlier.scrolled(at(800.0, 0), true, "e", true));
        assert!(earlier.scrolled(at(700.0, 1_000), true, "e", true));
        assert!(!earlier.scrolled(at(600.0, 1_100), true, "e", true));
        // Lost, so it is asked for again.
        assert!(earlier.scrolled(at(300.0, 2_600), true, "e", true));
        // Small pages, by themselves: four for one scroll.
        for (n, first) in ["d", "c", "b"].into_iter().enumerate() {
            let now = 3_000 + 100 * Millis::try_from(n).unwrap();
            assert!(earlier.scrolled(at(400.0, now), false, first, true));
            assert!(!earlier.scrolled(at(400.0, now), false, first, true));
        }
        assert!(!earlier.scrolled(at(400.0, 3_500), false, "a", true));
        assert!(earlier.scrolled(at(300.0, 4_000), true, "a", true));
        // One that fills the view, or a reader who turned back, ends it.
        assert!(!earlier.scrolled(at(1_900.0, 4_100), false, "9", true));
        assert!(!earlier.scrolled(at(300.0, 4_200), false, "9", true));
        assert!(earlier.scrolled(at(200.0, 4_300), true, "9", true));
        assert!(!earlier.scrolled(at(260.0, 4_400), true, "9", true));
        assert!(!earlier.scrolled(at(260.0, 4_500), false, "8", true));
    }

    #[test]
    fn the_first_row_in_sight_asks_once_for_each_page() {
        let mut earlier = Earlier::default();
        assert!(earlier.at_top("b", 0));
        assert!(!earlier.at_top("b", 100));
        // A page of which nothing shows leaves the first item as it was.
        earlier.loading();
        assert!(earlier.at_top("b", 200));
        // Nobody scrolled, so the one after it does not come by itself.
        assert!(!earlier.scrolled(at(300.0, 300), false, "a", true));
    }

    /// A reader goes up `speed` points a second from the end of a conversation, a frame each 16 ms,
    /// for `seconds`. A page of `page` points comes `answer` ms after it was asked for. Every fifth
    /// frame a row turns out 90 points higher than was thought. How many ms they stood at the top,
    /// how many pages were asked for, and how many points were loaded and not seen at the end.
    fn scrolls(speed: f32, seconds: Millis, page: f32, answer: Millis) -> (Millis, usize, f32) {
        let mut earlier = Earlier::default();
        let (mut offset, mut max) = (9_400.0_f32, 9_400.0_f32);
        let (mut stood, mut pages, mut comes) = (0, 0, None);
        let mut told = None;
        for frame in 0..seconds * 1_000 / 16 {
            let now = frame * 16;
            if comes.is_some_and(|at| at <= now) {
                (comes, offset, max) = (None, offset + page, max + page);
            }
            if offset <= 0.0 {
                stood += 16;
            }
            offset = (offset - speed * 0.016).max(0.0);
            if frame % 5 == 0 && offset > 0.0 {
                (offset, max) = (offset + 90.0, max + 90.0);
            }
            // Nothing is told while nothing changes.
            if told.replace((offset, max)) == Some((offset, max)) {
                continue;
            }
            let there = pages - usize::from(comes.is_some());
            let place = Place {
                offset,
                max,
                height: 743.0,
                now,
            };
            if earlier.scrolled(place, true, &there.to_string(), comes.is_none()) {
                earlier.loading();
                pages += 1;
                comes = Some(now + answer);
            }
        }
        (stood, pages, offset)
    }

    #[test]
    fn a_fast_scroll_does_not_come_to_the_end_of_what_is_loaded() {
        // A server near by, one behind a line, and one that needs most of a second.
        for answer in [70, 210, 450, 800] {
            for speed in [600.0, 3_000.0, 5_400.0, 7_200.0] {
                let (stood, ..) = scrolls(speed, 5, 36_000.0, answer);
                assert_eq!(stood, 0, "{speed} points a second, {answer} ms");
            }
        }
        // Small pages too, where one of them lasts as long as its answer takes.
        assert_eq!(scrolls(5_400.0, 5, 6_000.0, 450).0, 0);
    }

    #[test]
    fn no_more_is_loaded_ahead_than_the_bound_and_a_page() {
        for (speed, answer) in [(8_000.0, 70), (8_000.0, 1_900), (20_000.0, 450)] {
            let (_, _, unseen) = scrolls(speed, 5, 6_000.0, answer);
            assert!(unseen <= 18_000.0, "{unseen} for nobody");
        }
        // Who goes slowly gets a page where the web app asks for it, or a little before.
        assert_eq!(scrolls(600.0, 5, 36_000.0, 210).1, 0);
        assert_eq!(scrolls(1_500.0, 5, 36_000.0, 210).1, 0);
    }

    #[test]
    fn a_quick_answer_brings_the_next_ask_nearer_and_a_slow_one_further_away() {
        let after = |took: Millis| {
            let mut earlier = Earlier::default();
            assert!(!earlier.scrolled(at(800.0, 0), true, "b", true));
            assert!(earlier.scrolled(at(700.0, 100), true, "b", true));
            earlier.loading();
            assert!(!earlier.scrolled(at(6_700.0, 100 + took), false, "a", true));
            earlier.answer()
        };
        assert_eq!(after(100), 600);
        assert_eq!(after(800), 1_200);
        assert_eq!(after(9_000), 2_000);
        // One that failed, and came after a press much later, says nothing.
        let mut fails = Earlier::default();
        assert!(!fails.scrolled(at(800.0, 0), true, "b", true));
        assert!(fails.scrolled(at(700.0, 100), true, "b", true));
        fails.loading();
        fails.forget_ask();
        assert!(!fails.scrolled(at(6_700.0, 60_000), false, "a", true));
        assert_eq!(fails.answer(), ANSWER);
    }

    #[test]
    fn a_line_that_became_slow_is_known_after_one_page() {
        let mut earlier = Earlier::default();
        assert!(!earlier.scrolled(at(300.0, 0), true, "c", true));
        assert!(earlier.scrolled(at(0.0, 16), true, "c", true));
        earlier.loading();
        // The reader waits at the top, and nothing tells of it until the page is there.
        assert!(!earlier.scrolled(at(6_000.0, 116), false, "b", true));
        assert_eq!(earlier.answer(), 600);
        assert!(earlier.scrolled(at(0.0, 10_000), true, "b", true));
        earlier.loading();
        assert!(!earlier.scrolled(at(6_000.0, 11_300), false, "a", true));
        assert_eq!(earlier.answer(), 1_950);
    }

    #[test]
    fn an_old_speed_does_not_count_while_something_else_moves_the_conversation() {
        let far = |offset: f32, now: Millis| Place {
            max: 50_000.0,
            ..at(offset, now)
        };
        let mut earlier = Earlier::default();
        let mut offset = 30_000.0;
        for frame in 0..30 {
            assert!(!earlier.scrolled(far(offset, frame * 16), true, "a", true));
            offset -= 128.0;
        }
        // An agent writes on for two seconds, or a jump glides.
        for frame in 30..155 {
            assert!(!earlier.scrolled(far(5_120.0, frame * 16), false, "a", true));
        }
        assert!(!earlier.scrolled(far(5_000.0, 155 * 16), true, "a", true));
    }
}
