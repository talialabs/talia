//! The pop-up of one login's part of a bar on the limits page: it opens under a resting pointer,
//! and stays once it was opened by a press (`SegmentPopoverContext` in `UsageLimitsPooled.tsx`).

use rune::WakeKey;
use talia_native_client::time::Millis;

use super::Main;
use super::rest::Rest;

pub const WAKE: WakeKey = WakeKey::new(261);

/// Every part on the page shares one pop-up. A part is known by its window and its login, never by
/// its place: which part stands where changes as the limits are read.
#[derive(Debug, Default)]
pub struct State {
    rest: Rest,
    pressed: Option<String>,
    /// The part whose address is shown.
    revealed: Option<String>,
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
