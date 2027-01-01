//! Messages over the window wherever the user is: how long each stays, what stops its clock, and
//! which are on top. As the web app's toasts (`ui/toast.tsx` on Base UI's). No drawing here.

pub mod detail;
pub mod spoken;
pub mod undo;

use crate::time::Millis;

/// How long a message stays, unless it says otherwise (Base UI's default).
pub const LASTING: Millis = 5_000;
/// Messages that are drawn at once; those behind them wait, their time running.
pub const VISIBLE: usize = 3;
/// From this length the text of an error is cut to four lines until it is asked for.
const LONG: usize = 180;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Error,
    Warning,
    Success,
    Info,
    /// Something is under way. It stays until it is replaced or dismissed.
    Loading,
}

impl Kind {
    /// How long a message of this kind stays; none is for good.
    #[must_use]
    pub fn lasting(self) -> Option<Millis> {
        (self != Self::Loading).then_some(LASTING)
    }
}

/// Whether the text of a message of this kind is long enough to be cut.
#[must_use]
pub fn is_long(kind: Kind, text: &str) -> bool {
    // The web app counts as JavaScript does.
    kind == Kind::Error && text.encode_utf16().count() >= LONG
}

/// Why no message's time runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hold {
    /// The pointer is over the messages.
    Pointer,
    /// The keyboard is on one of them.
    Keyboard,
    /// The window does not have the keyboard.
    Away,
}

#[derive(Debug)]
struct Clock {
    /// What is left of its time.
    left: Millis,
    /// Since when that time runs; none while it is stopped or has not been looked at.
    since: Option<Millis>,
}

impl Clock {
    fn stop(&mut self, now: Millis) {
        if let Some(since) = self.since.take() {
            self.left = (self.left - (now - since)).max(0);
        }
    }
}

#[derive(Debug)]
pub struct Entry<T> {
    pub id: u64,
    pub item: T,
    clock: Option<Clock>,
}

/// The messages, the newest first.
#[derive(Debug)]
pub struct Stack<T> {
    entries: Vec<Entry<T>>,
    last: u64,
    pointer: bool,
    keyboard: bool,
    away: bool,
}

impl<T> Default for Stack<T> {
    fn default() -> Self {
        Self {
            entries: Vec::new(),
            last: 0,
            pointer: false,
            keyboard: false,
            away: false,
        }
    }
}

fn clock(lasting: Option<Millis>) -> Option<Clock> {
    lasting.map(|left| Clock { left, since: None })
}

impl<T> Stack<T> {
    /// Puts a message on top. Its time runs from the next [`Stack::tick`].
    pub fn push(&mut self, item: T, lasting: Option<Millis>) -> u64 {
        self.last += 1;
        let entry = Entry {
            id: self.last,
            item,
            clock: clock(lasting),
        };
        self.entries.insert(0, entry);
        self.last
    }

    /// Puts another message where the one with `id` is, with its whole time; on top if that one
    /// is gone.
    pub fn replace(&mut self, id: u64, item: T, lasting: Option<Millis>) {
        let entry = Entry {
            id,
            item,
            clock: clock(lasting),
        };
        match self.entries.iter_mut().find(|entry| entry.id == id) {
            Some(old) => *old = entry,
            None => self.entries.insert(0, entry),
        }
    }

    pub fn remove(&mut self, id: u64) -> Option<T> {
        let at = self.entries.iter().position(|entry| entry.id == id)?;
        let entry = self.entries.remove(at);
        self.settle();
        Some(entry.item)
    }

    /// Without messages there is nothing the pointer or the keyboard could be on, and neither
    /// would say that it left.
    fn settle(&mut self) {
        if self.entries.is_empty() {
            self.pointer = false;
            self.keyboard = false;
        }
    }

    #[must_use]
    pub fn entries(&self) -> &[Entry<T>] {
        &self.entries
    }

    pub fn get_mut(&mut self, id: u64) -> Option<&mut T> {
        let entry = self.entries.iter_mut().find(|entry| entry.id == id)?;
        Some(&mut entry.item)
    }

    /// The pointer or the keyboard is on the messages: all of them are spread out.
    #[must_use]
    pub fn is_spread(&self) -> bool {
        self.pointer || self.keyboard
    }

    /// Stops or starts the clocks.
    pub fn hold(&mut self, hold: Hold, on: bool, now: Millis) {
        match hold {
            Hold::Pointer => self.pointer = on,
            Hold::Keyboard => self.keyboard = on,
            Hold::Away => self.away = on,
        }
        if on {
            self.stop(now);
        }
        self.settle();
    }

    /// Stops every clock. The next [`Stack::tick`] starts those of the messages that can be seen.
    pub fn stop(&mut self, now: Millis) {
        for clock in self.entries.iter_mut().filter_map(|e| e.clock.as_mut()) {
            clock.stop(now);
        }
    }

    pub fn items_mut(&mut self) -> impl Iterator<Item = &mut T> {
        self.entries.iter_mut().map(|entry| &mut entry.item)
    }

    /// Takes away those whose time is over. `shown` says whether one can be seen now: the time of
    /// one that cannot does not run. True when one went.
    pub fn tick(&mut self, now: Millis, shown: impl Fn(&T) -> bool) -> bool {
        let held = self.is_spread() || self.away;
        let before = self.entries.len();
        self.entries.retain_mut(|entry| {
            let Some(clock) = entry.clock.as_mut() else {
                return true;
            };
            if held || !shown(&entry.item) {
                clock.stop(now);
                return true;
            }
            match clock.since {
                Some(since) => now - since < clock.left,
                None => {
                    clock.since = Some(now);
                    clock.left > 0
                }
            }
        });
        self.settle();
        before != self.entries.len()
    }

    /// When the next message goes, as far as the clocks run.
    #[must_use]
    pub fn next_due(&self) -> Option<Millis> {
        { self.entries.iter() }
            .filter_map(|entry| entry.clock.as_ref())
            .filter_map(|clock| Some(clock.since? + clock.left))
            .min()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(stack: &Stack<&str>) -> Vec<u64> {
        stack.entries().iter().map(|entry| entry.id).collect()
    }

    #[test]
    fn a_message_goes_after_its_time_and_one_that_stays_does_not() {
        let mut stack = Stack::default();
        let gone = stack.push("gone", Kind::Error.lasting());
        let kept = stack.push("kept", Kind::Loading.lasting());
        assert_eq!(ids(&stack), [kept, gone]);
        assert!(!stack.tick(1_000, |_| true));
        assert_eq!(stack.next_due(), Some(6_000));
        assert!(!stack.tick(5_999, |_| true));
        assert!(stack.tick(6_000, |_| true));
        assert_eq!(ids(&stack), [kept]);
        assert_eq!(stack.next_due(), None);
    }

    #[test]
    fn no_time_runs_while_the_pointer_is_over_them_or_the_window_is_left() {
        let mut stack = Stack::default();
        stack.push("one", Some(1_000));
        stack.tick(0, |_| true);
        stack.hold(Hold::Pointer, true, 400);
        assert_eq!(stack.next_due(), None);
        assert!(!stack.tick(10_000, |_| true));
        stack.hold(Hold::Away, true, 10_000);
        stack.hold(Hold::Pointer, false, 20_000);
        assert!(!stack.tick(30_000, |_| true));
        stack.hold(Hold::Away, false, 30_000);
        stack.tick(30_000, |_| true);
        assert_eq!(stack.next_due(), Some(30_600));
        assert!(stack.tick(30_600, |_| true));
    }

    #[test]
    fn the_time_of_one_that_is_put_aside_goes_on_when_it_is_seen_again() {
        let mut stack = Stack::default();
        stack.push("one", Some(1_000));
        stack.tick(0, |_| true);
        stack.stop(400);
        assert_eq!(stack.next_due(), None);
        assert!(!stack.tick(10_000, |_| false));
        stack.tick(20_000, |_| true);
        assert_eq!(stack.next_due(), Some(20_600));
    }

    #[test]
    fn no_time_runs_while_the_keyboard_is_on_them() {
        let mut stack = Stack::default();
        stack.push("one", Some(1_000));
        stack.tick(0, |_| true);
        stack.hold(Hold::Keyboard, true, 400);
        assert!(stack.is_spread());
        assert!(!stack.tick(10_000, |_| true));
        stack.hold(Hold::Keyboard, false, 10_000);
        stack.tick(10_000, |_| true);
        assert_eq!(stack.next_due(), Some(10_600));
    }

    #[test]
    fn the_time_of_one_that_cannot_be_seen_waits() {
        let mut stack = Stack::default();
        stack.push("elsewhere", Some(1_000));
        stack.tick(0, |_| true);
        assert!(!stack.tick(700, |_| false));
        assert!(!stack.tick(9_000, |_| false));
        stack.tick(9_000, |_| true);
        assert_eq!(stack.next_due(), Some(9_300));
    }

    #[test]
    fn a_message_is_replaced_where_it_stands_with_its_whole_time() {
        let mut stack = Stack::default();
        let first = stack.push("first", Kind::Loading.lasting());
        let second = stack.push("second", None);
        stack.replace(first, "done", Kind::Success.lasting());
        assert_eq!(ids(&stack), [second, first]);
        stack.tick(100, |_| true);
        assert_eq!(stack.next_due(), Some(5_100));
        assert_eq!(stack.remove(first), Some("done"));
        stack.replace(first, "back", None);
        assert_eq!(ids(&stack), [first, second]);
    }

    #[test]
    fn the_pointer_is_forgotten_with_the_last_message() {
        let mut stack = Stack::default();
        let id = stack.push("one", None);
        stack.hold(Hold::Pointer, true, 0);
        stack.remove(id);
        assert!(!stack.is_spread());
    }

    #[test]
    fn only_the_long_text_of_an_error_is_cut() {
        let long = "x".repeat(180);
        assert!(is_long(Kind::Error, &long));
        assert!(!is_long(Kind::Warning, &long));
        assert!(!is_long(Kind::Error, &long[1..]));
    }
}
