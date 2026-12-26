//! The times until a limit is reset go down while they are looked at: those on the usage page and
//! those in the details card. They say minutes, so once a minute is enough.

use std::time::Duration;

use rune::{Tx, WakeKey};
use talia_native_client::connection::State as Connection;
use talia_native_client::time::Millis;
use talia_native_client::usage::pools;

use super::pages::Page;
use super::{App, Main};

const WAKE: WakeKey = WakeKey::new(294);
const MINUTE: Millis = 60_000;

/// Until the next full minute.
fn left(now: Millis) -> Duration {
    Duration::from_millis((MINUTE - now.rem_euclid(MINUTE)).unsigned_abs())
}

/// By the time of day, which goes on while the computer sleeps. By the computer's own clock: that of
/// a scene stands still, and would wake at once and again.
fn wake(after: Duration, tx: &mut Tx) {
    let after = Millis::try_from(after.as_millis()).unwrap_or(MINUTE);
    tx.wake_at_unix_key(WAKE, crate::clock() + after);
}

impl App {
    pub(super) fn limits_tick(&mut self, now: Millis, tx: &mut Tx) -> bool {
        let (changed, next) = self.count_limits_down(now, tx.window_visible());
        match next {
            Some(next) => wake(next, tx),
            None => tx.cancel_wake(WAKE),
        }
        changed
    }

    /// A time came into the card, perhaps after the last look at what is due.
    pub(crate) fn limits_time_came(&mut self, tx: &mut Tx) {
        wake(left(self.time()), tx);
    }

    /// Whether a time that is on the screen says something else by now, and how long until it does
    /// again: none while there is no such time, or the window is not `seen`.
    #[doc(hidden)]
    pub fn count_limits_down(&mut self, now: Millis, seen: bool) -> (bool, Option<Duration>) {
        if !seen {
            return (false, None);
        }
        let mut shown = false;
        let mut changed = self.each_on_window(|app| {
            let on = app.main().is_some_and(Main::shows_usage);
            shown |= on;
            on && app.count_page_down(now)
        });
        if self.card_times.get() {
            shown = true;
            changed |= self.now / MINUTE != now / MINUTE;
        }
        (changed, shown.then(|| left(now)))
    }

    fn count_page_down(&mut self, now: Millis) -> bool {
        let Some(main) = self.main_mut() else {
            return false;
        };
        if main.usage.limits_now / MINUTE == now / MINUTE {
            return false;
        }
        main.usage.limits_now = now;
        self.ask_after_resets(now);
        true
    }

    /// Asks every machine on the page that still reports a window whose reset has passed.
    fn ask_after_resets(&mut self, now: Millis) {
        let Some(main) = self.main() else {
            return;
        };
        let hidden: Vec<&str> = main.usage.hidden().iter().map(|one| one.driver()).collect();
        let due: Vec<String> = { self.usage_machines().into_iter() }
            .filter(|one| one.chosen)
            .filter(|one| (one.main).is_some_and(|main| main.reset_passed(&hidden, now)))
            .map(|one| one.id)
            .collect();
        for id in due {
            if let Some(main) = self.usage_screen(&id) {
                main.refresh_after_reset(now);
            }
        }
    }
}

impl Main {
    /// The page covers the panes whatever they hold, or is a pane's tab.
    fn shows_usage(&self) -> bool {
        let usage = |main: &Self| main.page() == Some(Page::Usage);
        self.settings_page().is_none() && (usage(self) || self.of_panes(usage).contains(&true))
    }

    /// Whether a window was reset since the limits were last asked for because of that.
    fn reset_passed(&self, hidden: &[&str], now: Millis) -> bool {
        let config = self.server_config();
        if self.usage.limits_refreshing
            || !config.loaded()
            || !matches!(self.view.connection, Connection::Connected { .. })
        {
            return false;
        }
        // A clock that was set back does not hold for a day what was asked in its future.
        let asked = self.usage.resets_asked;
        let asked = if asked > now { Millis::MIN } else { asked };
        let resets = pools::resets(config.value(), hidden);
        resets.into_iter().any(|at| at <= now && at > asked)
    }
}
