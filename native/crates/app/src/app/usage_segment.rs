//! The pop-up of one login's part of a bar on the limits page: it opens under a resting pointer,
//! and stays once it was opened by a press (`SegmentPopoverContext` in `UsageLimitsPooled.tsx`).

use rune::WakeKey;
use talia_native_client::time::Millis;
use talia_native_client::usage::pools::{self, Column};

use super::rest::Rest;
use super::{App, Main};

pub const WAKE: WakeKey = WakeKey::new(261);

/// Every part on the page shares one pop-up. A part is known by its window and its login, never by
/// its place: which part stands where changes as the limits are read.
#[derive(Debug, Default)]
pub struct State {
    rest: Rest,
    pressed: Option<String>,
    /// The part whose address is shown.
    revealed: Option<String>,
    /// The part whose pop-up was closed by a key and gives the keyboard back to it.
    closed: Option<String>,
}

/// What a part is known by.
#[must_use]
pub fn part_of(driver: &str, window: &str, login: &str) -> String {
    format!("{driver}\0{window}\0{login}")
}

impl App {
    /// The pop-up goes with its part of the bar, so that it does not come back by itself.
    pub(super) fn segment_settles(&mut self) {
        let open = self.main().and_then(Main::usage_segment);
        let Some(open) = open.map(|(part, _)| part.to_owned()) else {
            return;
        };
        let drawn = self.of_limits(|places, hidden, now| {
            pools::read(places, hidden, now).pools.iter().any(|pool| {
                pool.windows.iter().any(|window| {
                    window.columns.iter().any(|column| match column {
                        Column::Segment(one) => {
                            part_of(&pool.driver, &window.key, &one.login) == open
                        }
                        _ => false,
                    })
                })
            })
        });
        if !drawn && let Some(main) = self.main_mut() {
            main.close_segment();
        }
    }
}

impl Main {
    /// The part whose pop-up is open, and whether a press opened it.
    #[must_use]
    pub fn usage_segment(&self) -> Option<(&str, bool)> {
        let state = &self.usage.segment;
        let pressed = state.pressed.as_deref().map(|part| (part, true));
        pressed.or_else(|| Some((state.rest.shown()?, false)))
    }

    /// The pointer came onto a part. Returns when to look again.
    pub fn point_at_segment(&mut self, part: &str, now: Millis) -> Option<Millis> {
        let state = &mut self.usage.segment;
        if state.pressed.is_some() {
            return None;
        }
        let due = state.rest.point(part, now);
        state.revealed.take_if(|shown| shown != part);
        due
    }

    /// The keyboard came onto a part, which shows its card as a resting pointer does. The pop-up
    /// that a press opened over another part goes.
    pub fn focus_segment(&mut self, part: &str) {
        let state = &mut self.usage.segment;
        let given_back = state.closed.take().is_some_and(|closed| closed == part);
        if given_back || state.pressed.as_deref() == Some(part) {
            return;
        }
        state.pressed = None;
        state.revealed.take_if(|shown| shown != part);
        state.rest.show(part);
    }

    /// The keyboard has left the pop-up that a press opened. Another part's card may be open by
    /// now, which stays.
    pub fn left_segment(&mut self) {
        if self.usage.segment.pressed.is_some() {
            self.close_segment();
        }
    }

    /// A key closed the pop-up: the keyboard goes back to its part, which shows no card for that.
    pub fn give_back_segment(&mut self) {
        let closed = self.usage.segment.pressed.take();
        self.close_segment();
        self.usage.segment.closed = closed;
    }

    /// The pointer came into the pop-up, which stays.
    pub fn stay_in_segment(&mut self) {
        self.usage.segment.rest.stay();
    }

    /// The pointer left a part, or its pop-up. Returns when to look again.
    pub fn leave_segment(&mut self, part: &str, now: Millis) -> Option<Millis> {
        self.usage.segment.rest.leave(part, now)
    }

    /// A press opens the pop-up for good, or closes the one it opened.
    pub fn press_segment(&mut self, part: &str) {
        let state = &mut self.usage.segment;
        let again = state.pressed.as_deref() == Some(part);
        state.rest = Rest::default();
        state.revealed.take_if(|shown| again || shown != part);
        state.pressed = (!again).then(|| part.to_owned());
    }

    pub fn close_segment(&mut self) {
        self.usage.segment = State::default();
    }

    #[must_use]
    pub fn segment_address_shown(&self, part: &str) -> bool {
        self.usage.segment.revealed.as_deref() == Some(part)
    }

    pub fn toggle_segment_address(&mut self, part: &str) {
        let shown = self.segment_address_shown(part);
        self.usage.segment.revealed = (!shown).then(|| part.to_owned());
    }

    /// Opens or closes the pop-up whose wait is over. Returns whether it did, and when to look
    /// again.
    pub(super) fn segment_tick(&mut self, now: Millis) -> (bool, Option<Millis>) {
        let state = &mut self.usage.segment;
        let (turned, due) = state.rest.tick(now);
        if turned && state.rest.shown().is_none() && state.pressed.is_none() {
            state.revealed = None;
        }
        (turned, due)
    }
}
