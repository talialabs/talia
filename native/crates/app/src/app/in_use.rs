//! Whether somebody is there to see what a clock would read. The web app's clocks stand still while
//! the window is hidden and after six minutes without a key or the pointer
//! (`apps/web/src/hooks/useLiveRefresh.ts`); the next key or movement starts them again.

use std::time::Instant;

use talia_native_client::time::Millis;

/// `LIVE_REFRESH_IDLE_AFTER_MS`.
const IDLE_AFTER: Millis = 360_000;

#[derive(Default)]
pub struct InUse {
    /// The last input seen, and when it was seen.
    input: Option<Instant>,
    last: Option<Millis>,
    /// What was said last: in use, and in front.
    before: (bool, bool),
}

/// How the app is looked at now.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Look {
    /// The window is there to be seen, and somebody used it lately.
    pub used: bool,
    /// Somebody came back to it with this look: from another window, or after a pause.
    pub came: bool,
}

/// Where a server's panes are on the window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Place {
    /// It has the keyboard: the details card is of its thread.
    Front,
    Beside,
    /// The settings or the usage lie over them.
    Covered,
}

impl InUse {
    /// Looked at with every poll, which each input brings. A start counts as use.
    pub(super) fn look(
        &mut self,
        input: Option<Instant>,
        visible: bool,
        focused: bool,
        now: Millis,
    ) -> Look {
        if input != self.input || self.last.is_none() {
            self.input = input;
            self.last = Some(now);
        }
        let used = visible && self.last.is_some_and(|last| now - last < IDLE_AFTER);
        let (was_used, was_focused) = std::mem::replace(&mut self.before, (used, focused));
        let came = used && (!was_used || focused && !was_focused);
        Look { used, came }
    }

    /// As if a key was pressed, for tests: their input is none of a window.
    pub fn touch(&mut self, now: Millis) {
        self.last = Some(now);
    }
}
