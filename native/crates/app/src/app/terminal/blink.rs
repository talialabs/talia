//! The cursor of the terminal that has the keyboard: it blinks where the program left it blinking,
//! and stands still under reduced motion, in a window that is left and where it is not drawn.

use std::cell::Cell;

use super::Id;
use crate::app::Main;

/// How long the cursor is on, and how long off, as upstream's is.
const EVERY: i64 = 500;

#[derive(Default)]
pub(crate) struct Blink {
    focused: Option<Id>,
    off: bool,
    due: Option<i64>,
    /// The view drew the focused terminal since the last turn.
    drawn: Cell<bool>,
}

impl Main {
    /// A terminal's screen got the keyboard, or lost it.
    pub(crate) fn terminal_focused(&mut self, terminal: &str, focused: bool) {
        let Some(id) = self.term_id(terminal) else {
            return;
        };
        let blink = &mut self.terminal.blink;
        if focused {
            blink.focused = Some(id);
        } else if blink.focused.as_ref() == Some(&id) {
            blink.focused = None;
        }
        blink.off = false;
        blink.due = None;
        blink.drawn.set(true);
    }

    /// Whether this terminal's cursor is in the dark half of its blink. Asked by what draws it.
    pub(crate) fn terminal_cursor_off(&self, terminal: &str) -> bool {
        let blink = &self.terminal.blink;
        let focused = blink.focused.is_some() && blink.focused == self.term_id(terminal);
        if focused {
            blink.drawn.set(true);
        }
        focused && blink.off
    }

    pub(super) fn blink_tick(&mut self, now: i64, still: bool) -> (bool, Option<i64>) {
        let blinks = !still
            && (self.terminal.blink.focused.as_ref())
                .and_then(|id| self.terminal.terms.get(id))
                .is_some_and(|term| term.screen.cursor.is_some_and(|one| one.blinks));
        let blink = &mut self.terminal.blink;
        let passed = blink.due.is_some_and(|due| due <= now);
        // A turn went by without it being drawn: its tab is not in front.
        if !blinks || (passed && !blink.drawn.replace(false)) {
            let was = std::mem::take(&mut blink.off);
            blink.due = None;
            return (was, None);
        }
        if passed {
            blink.off = !blink.off;
        }
        if passed || blink.due.is_none() {
            blink.due = Some(now + EVERY);
        }
        (passed, blink.due)
    }
}
