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
    used: Option<Millis>,
}

impl InUse {
    /// Looked at with every poll, which each input brings. A start counts as use.
    pub(super) fn look(&mut self, input: Option<Instant>, visible: bool, now: Millis) -> bool {
        if input != self.input || self.used.is_none() {
            self.input = input;
            self.used = Some(now);
        }
        visible && self.used.is_some_and(|used| now - used < IDLE_AFTER)
    }

    /// As if a key was pressed, for tests: their input is none of a window.
    pub fn touch(&mut self, now: Millis) {
        self.used = Some(now);
    }
}
