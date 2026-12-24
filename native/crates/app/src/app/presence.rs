//! Whether somebody is at this computer. A restart into another version begins only then: behind a
//! locked or sleeping screen a window gets no frame, and a version that shows none is taken for one
//! that does not start ([`talia_native_client::updater::swap`]).

use std::time::Duration;

use rune::PowerEvent;

/// Displays go to sleep after a minute without a touch at the earliest.
const TOUCHED: Duration = Duration::from_secs(50);
/// Whoever writes or presses pauses for less than this.
const PAUSE: Duration = Duration::from_secs(5);

pub struct Presence {
    locked: bool,
    /// Another person's session is on the screen.
    elsewhere: bool,
    /// How long nobody has touched the computer. None where that is not known.
    pub idle: fn() -> Option<Duration>,
}

impl Default for Presence {
    fn default() -> Self {
        Self {
            locked: false,
            elsewhere: false,
            idle: || None,
        }
    }
}

impl Presence {
    pub fn heard(&mut self, event: PowerEvent) {
        match event {
            PowerEvent::ScreenLocked => self.locked = true,
            PowerEvent::ScreenUnlocked => self.locked = false,
            PowerEvent::SessionInactive => self.elsewhere = true,
            PowerEvent::SessionActive => self.elsewhere = false,
            _ => {}
        }
    }

    #[must_use]
    pub fn is_there(&self) -> bool {
        !self.locked && !self.elsewhere && (self.idle)().is_none_or(|idle| idle < TOUCHED)
    }

    /// Somebody is there, and neither writes nor presses at the moment.
    #[must_use]
    pub fn pauses(&self) -> bool {
        self.is_there() && (self.idle)().is_none_or(|idle| idle >= PAUSE)
    }
}
