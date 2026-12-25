//! The pointer rests on something, and a card opens over it: when it does, and when it goes.

use talia_native_client::time::Millis;

/// The web's shared tooltip: how long the pointer rests before the card opens, how soon after one
/// closed the next opens at once, and how long the pointer has to get from the row into the card.
const OPEN_AFTER: Millis = 600;
const REOPEN_WITHIN: Millis = 400;
const CLOSE_AFTER: Millis = 100;

#[derive(Debug, Default)]
pub(super) struct Rest {
    /// What is under the pointer, or whose card is open.
    on: Option<String>,
    open: bool,
    /// When a closed card opens, and an open one closes.
    due: Option<Millis>,
    closed: Option<Millis>,
}

impl Rest {
    /// Whose card is open.
    pub fn shown(&self) -> Option<&str> {
        self.on.as_deref().filter(|_| self.open)
    }

    /// The pointer came onto it. Returns when to look again.
    pub fn point(&mut self, on: &str, now: Millis) -> Option<Millis> {
        let same = self.on.as_deref() == Some(on);
        let at_once = self.open || self.closed.is_some_and(|at| now - at < REOPEN_WITHIN);
        self.on = Some(on.to_owned());
        self.open = (same && self.open) || at_once;
        self.due = (!self.open).then(|| now + OPEN_AFTER);
        self.due
    }

    /// The keyboard came onto it: its card opens at once.
    pub fn show(&mut self, on: &str) {
        self.on = Some(on.to_owned());
        self.open = true;
        self.due = None;
    }

    /// The pointer came into the open card, which stays.
    pub fn stay(&mut self) {
        if self.open {
            self.due = None;
        }
    }

    /// The pointer left it, or its card. Returns when to look again.
    pub fn leave(&mut self, on: &str, now: Millis) -> Option<Millis> {
        if self.on.as_deref() != Some(on) {
            return None;
        }
        if self.open {
            self.due = Some(now + CLOSE_AFTER);
        } else {
            self.on = None;
            self.due = None;
        }
        self.due
    }

    pub fn close(&mut self, now: Millis) {
        if self.open {
            self.closed = Some(now);
        }
        self.on = None;
        self.open = false;
        self.due = None;
    }

    /// Opens or closes the card whose wait is over. Returns whether it did, and when to look again.
    pub fn tick(&mut self, now: Millis) -> (bool, Option<Millis>) {
        match self.due {
            Some(due) if due > now => (false, Some(due)),
            Some(_) if self.open => {
                self.close(now);
                (true, None)
            }
            Some(_) => {
                self.open = true;
                self.due = None;
                (true, None)
            }
            None => (false, None),
        }
    }
}
