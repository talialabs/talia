//! When the page of earlier messages is asked for by itself: ahead of a reader who scrolls up, the
//! further ahead the faster they go. After the web app's `state/threadHistoryAutoLoad.ts`.

use crate::time::Millis;

/// What is asked for ahead of the reader, in heights of the conversation and in points.
const AHEAD: (f32, f32) = (1.25, 700.0);
const AHEAD_MOST: (f32, f32) = (3.0, 2_400.0);
/// So much of a short conversation at most, or its end would be ahead of its start.
const AHEAD_PART: f32 = 0.65;
/// How far a scroll goes on, in seconds of its speed.
const AHEAD_SECONDS: f32 = 0.6;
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
    in_a_row: u32,
    /// The reader has not turned back since then, and the page has not been seen to come.
    goes_on: bool,
}

/// How far from the top a page is asked for (`resolveThreadHistoryPrefetchDistance`).
fn ahead(height: f32, speed: f32, max: f32) -> f32 {
    let mut base = (height * AHEAD.0).max(AHEAD.1);
    if max > 0.0 {
        base = base.min(max * AHEAD_PART);
    }
    let most = (height * AHEAD_MOST.0).max(AHEAD_MOST.1);
    (base + speed.clamp(0.0, FASTEST) * AHEAD_SECONDS).min(most)
}

impl Earlier {
    /// The conversation stands at `place`, moved there by the reader or not. `first` is the first
    /// item that is loaded, and `more` whether there is a page before it and none on its way. True
    /// when that is to be asked for now.
    pub fn scrolled(&mut self, place: Place, by_hand: bool, first: &str, more: bool) -> bool {
        let before = self.seen.take();
        let mut speed = 0.0;
        let mut moved = 0.0;
        // Where a page came in, the place moves by the height of the page.
        if let Some(before) = before.filter(|before| by_hand && before.first == first) {
            moved = place.offset - before.place.offset;
            let took = place.now - before.place.now;
            let grown = (place.max + place.height) - (before.place.max + before.place.height);
            if (1..=PAUSE).contains(&took) && grown.abs() <= 2.0 {
                #[expect(clippy::cast_precision_loss, reason = "at most PAUSE")]
                let now = moved / took.max(8) as f32 * 1_000.0;
                speed = before.speed * 0.6 + now.clamp(-FASTEST, FASTEST) * 0.4;
            }
        }
        self.seen = Some(Seen {
            place,
            speed,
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
            && place.offset <= ahead(place.height, -speed, place.max)
            && self.ask(first, place.now, 1)
    }

    /// The first row is in sight, however it came there. No scroll goes on after that page.
    pub fn at_top(&mut self, first: &str, now: Millis) -> bool {
        let asks = self.ask(first, now, 1);
        self.goes_on &= !asks;
        asks
    }

    /// The page asked for is on its way: once there is one before it, that is another.
    pub fn loading(&mut self) {
        self.since = None;
    }

    fn ask(&mut self, first: &str, now: Millis, in_a_row: u32) -> bool {
        let waits = self.asked.as_deref() == Some(first) && { self.since }
            .is_some_and(|since| (0..LOST).contains(&(now - since)));
        if waits {
            return false;
        }
        self.asked = Some(first.to_owned());
        self.since = Some(now);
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
        assert!((ahead(600.0, 0.0, 10_000.0) - 750.0).abs() < 0.1);
        assert!((ahead(400.0, 0.0, 10_000.0) - 700.0).abs() < 0.1);
        assert!((ahead(600.0, 0.0, 1_000.0) - 650.0).abs() < 0.1);
        assert!((ahead(600.0, 1_000.0, 10_000.0) - 1_350.0).abs() < 0.1);
        assert!((ahead(600.0, 9_000.0, 10_000.0) - 2_400.0).abs() < 0.1);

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
}
