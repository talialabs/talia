//! The times until a limit is reset go down while they are looked at: those on the usage page and
//! those in the details card. They say minutes, so once a minute is enough.

use std::time::Duration;

use rune::{Tx, WakeKey};
use talia_native_client::connection::State as Connection;
use talia_native_client::time::Millis;
use talia_native_client::usage::pools::{self, Column};

use super::pages::Page;
use super::{App, Main};

const WAKE: WakeKey = WakeKey::new(294);
const MINUTE: Millis = 60_000;

impl App {
    pub(super) fn limits_tick(&mut self, now: Millis, tx: &mut Tx) -> bool {
        let (changed, next) = self.count_limits_down(now, tx.window_visible());
        match next {
            Some(next) => tx.wake_after_key(WAKE, next),
            None => tx.cancel_wake(WAKE),
        }
        changed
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
        // As it was drawn, so that the time of a reset that has passed since goes too.
        if self.main().is_some_and(|main| main.card_counts(self.now)) {
            shown = true;
            changed |= self.now / MINUTE != now / MINUTE;
        }
        let left = MINUTE - now.rem_euclid(MINUTE);
        let next = shown.then(|| Duration::from_millis(left.unsigned_abs()));
        (changed, next)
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
    fn shows_usage(&self) -> bool {
        self.settings_page().is_none() && { self.of_panes(|main| main.page() == Some(Page::Usage)) }
            .contains(&true)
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
        let place = pools::Place {
            id: "",
            label: "",
            config: config.value(),
        };
        let read = pools::read(&[place], hidden, now);
        let windows = read.pools.iter().flat_map(|pool| &pool.windows);
        windows.flat_map(|window| &window.columns).any(|column| {
            let Column::Segment(one) = column else {
                return false;
            };
            let passed = |at| at <= now && at > self.usage.resets_asked;
            one.resets_at.is_some_and(passed)
        })
    }

    /// The details card is on the screen and says when a limit is reset.
    fn card_counts(&self, now: Millis) -> bool {
        let counts = |main: &Self| {
            let seen = if main.card_inline.get() {
                !main.details_hidden()
            } else {
                main.card_floats()
            };
            seen && main.card_shows("usage")
                && main.limits_details(now).is_some_and(|details| {
                    details.groups.iter().any(|group| {
                        (group.plain || main.limits_open(&group.key, group.shut.weekly.is_none()))
                            && group.rows.iter().any(|row| row.reset.is_some())
                    })
                })
        };
        self.settings_page().is_none()
            && self
                .card_pane()
                .and_then(|pane| self.with_pane(pane, counts))
                == Some(true)
    }
}
