//! How far each pane's row of tabs is scrolled, and what is hidden at its ends (the web app's
//! `PaneTabs.tsx` and `useRevealActiveTab.ts`).

use super::*;

/// The button at an end of the row, and the fade beside it: a shown tab stands clear of both.
pub const END: f32 = 48.0;
/// Less than this is not hidden.
const HIDDEN: f32 = 0.5;

/// One pane's row, as it was drawn last.
#[derive(Default)]
pub struct Strip {
    offset: f32,
    max: f32,
    wide: f32,
    /// The shown tab, and how wide it is. None before it is drawn.
    shown: Option<(String, f32)>,
    /// The row was drawn anew, and goes back to where it was.
    back: bool,
}

/// What follows from a change of the row.
#[derive(Default)]
pub struct Moved {
    /// It has to be drawn again.
    pub looks: bool,
    /// Where it should be instead, for the row that was drawn anew.
    pub back: Option<f32>,
    /// The shown tab may be out of sight now.
    pub reveals: bool,
}

impl Strip {
    /// Whether something is hidden before and after what is seen.
    #[must_use]
    pub fn hides(&self) -> [bool; 2] {
        [self.offset > HIDDEN, self.offset < self.max - HIDDEN]
    }

    /// The room a shown tab keeps at the ends. One that is too wide for that has none.
    #[must_use]
    pub fn margin(&self) -> f32 {
        let tab = self.shown.as_ref().map_or(0.0, |(_, wide)| *wide);
        if self.wide > 0.0 && tab + 2.0 * END > self.wide {
            0.0
        } else {
            END
        }
    }

    /// Where a press of a button at an end goes: by what is seen between the ends, and all the way
    /// when little would be left.
    #[must_use]
    pub fn step(&self, on: bool) -> f32 {
        let step = (self.wide - 2.0 * END).max(self.wide / 2.0);
        let to = if on {
            self.offset + step
        } else {
            self.offset - step
        };
        if on && self.max - to < END {
            self.max
        } else if !on && to < END {
            0.0
        } else {
            to
        }
    }

    #[must_use]
    pub fn is_end(&self, offset: f32) -> bool {
        offset <= HIDDEN || offset >= self.max - HIDDEN
    }

    /// `still`: it did not scroll, but was drawn anew or has another size.
    fn moved(&mut self, offset: f32, max: f32, wide: f32, still: bool) -> Moved {
        let before = (self.hides(), self.margin());
        let resized = (wide - self.wide).abs() > HIDDEN;
        (self.max, self.wide) = (max, wide);
        let was = self.offset.min(max);
        let back = still && (offset - was).abs() > HIDDEN;
        self.offset = if back { was } else { offset };
        let reveals = !back && (resized || self.back);
        self.back = back;
        Moved {
            looks: (self.hides(), self.margin()) != before,
            back: back.then_some(was),
            reveals: reveals && self.shown.is_some(),
        }
    }
}

impl Main {
    /// The pane's row. None before it is drawn.
    #[must_use]
    pub fn strip(&self) -> Option<&Strip> {
        self.drag.scrolled.get(&self.place)
    }

    pub fn strip_moved(&mut self, offset: f32, max: f32, wide: f32, still: bool) -> Moved {
        let strip = self.drag.scrolled.entry(self.place.clone()).or_default();
        let moved = strip.moved(offset, max, wide, still);
        // The tabs go along under a pointer that holds something still.
        if let Some(at) = self.held_at() {
            self.carry_to(at);
        }
        moved
    }

    /// The shown tab is drawn, this wide. True when it is another one, or was not as wide.
    pub fn shown_tab_drawn(&mut self, tab: &str, wide: f32) -> bool {
        let strip = self.drag.scrolled.entry(self.place.clone()).or_default();
        let same = { strip.shown.as_ref() }
            .is_some_and(|(id, was)| id == tab && (was - wide).abs() <= HIDDEN);
        if !same {
            strip.shown = Some((tab.to_owned(), wide));
        }
        !same
    }
}
