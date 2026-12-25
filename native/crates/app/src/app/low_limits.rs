//! The limit that the thread list warns of, over every paired server: the lowest that is not
//! hidden (`SidebarUsageLimitWarning.tsx`).

use talia_native_client::hidden_limits::hides;
use talia_native_client::limits::{Tight, tightest};

use super::notices::Notice;
use super::{App, Main};

impl App {
    #[must_use]
    pub fn low_limit(&self, main: &Main) -> Option<Tight> {
        let screens = self.every_screen(main);
        let servers = screens.filter_map(|(_, screen)| screen.limits_read());
        tightest(servers, self.now, |one| {
            hides(&self.hidden_limits, one, self.now)
        })
    }

    /// "Hide until it resets".
    pub(crate) fn hide_limit(&mut self, limit: &Tight) {
        let now = self.time();
        let saved = self.store.hide_limit(limit, now);
        self.hidden_limits =
            talia_native_client::hidden_limits::hide(self.hidden_limits.clone(), limit, now);
        if let (Err(error), Some(main)) = (saved, self.main_mut()) {
            let notice = Notice::error("The dismissal is not saved");
            main.notify(notice.text(error.to_string()));
        }
    }
}
