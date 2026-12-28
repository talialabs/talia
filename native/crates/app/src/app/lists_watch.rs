//! The lists of pull requests and of issues are read again by themselves while their page is on the
//! screen, at the web app's times (`useLiveRefresh` in `PullRequestsPage` and `IssuesPage`): every
//! five minutes, when somebody comes back to the app, and the pull requests when the server says
//! that they may have changed. A page that is opened, or shown over a new connection, reads them
//! anyway. What was read stays until something else is there, and stays when nothing comes.

use talia_native_client::connection::State as Connection;
use talia_native_client::pull_refresh::Told;
use talia_native_client::time::Millis;

use super::Main;
use super::in_use::{Look, Place};
use super::pages::Page;

const EVERY: Millis = 300_000;
/// What is younger is not read again on coming back to the app (`LIVE_REFRESH_MIN_INTERVAL_MS`).
const JUST_READ: Millis = 10_000;
/// Nor when it comes out from under the settings (`staleTimeMs`).
const FRESH: Millis = 30_000;

#[derive(Debug, Default)]
pub(super) struct State {
    pub(super) pulls: List,
    pub(super) issues: List,
    /// The settings lay over them at the last look.
    covered: bool,
}

/// When a list was read.
#[derive(Debug, Default)]
pub(super) struct List {
    /// None since it was asked for between two looks: the next one says when that was.
    read: Option<Millis>,
    /// The server said that it may have changed.
    told: bool,
}

impl List {
    /// It is asked for.
    pub(super) fn asked(&mut self) {
        self.read = None;
    }

    /// All of it is.
    pub(super) fn all_asked(&mut self) {
        *self = Self::default();
    }

    /// Whether it is to be read again, and when to look again. `idle`: no answer is on its way.
    fn due(
        &mut self,
        now: Millis,
        look: Look,
        appears: bool,
        idle: bool,
    ) -> (bool, Option<Millis>) {
        let age = now - *self.read.get_or_insert(now);
        let late = look.used && age >= EVERY;
        let back = look.came && age >= JUST_READ || appears && age >= FRESH;
        let due = idle && (self.told || back || late);
        let wait = if due || late { EVERY } else { EVERY - age };
        (due, look.used.then_some(now + wait))
    }
}

impl Main {
    /// Reads the lists on the screen that are due. Returns when to look again.
    pub(super) fn lists_watch_tick(
        &mut self,
        now: Millis,
        look: Look,
        place: Place,
    ) -> Option<Millis> {
        let covered = place == Place::Covered;
        let appears = std::mem::replace(&mut self.lists_watch.covered, covered) && !covered;
        if covered || !matches!(self.view.connection, Connection::Connected { .. }) {
            return None;
        }
        let pulls = if self.shows_page(Page::Pulls) {
            self.follow_pull_refreshes();
            let idle = !self.pulls.on_its_way();
            let (due, next) = self.lists_watch.pulls.due(now, look, appears, idle);
            if due {
                self.in_page(Page::Pulls, Self::read_pulls_again);
                self.lists_watch.pulls.read = Some(now);
            }
            next
        } else {
            self.lists_watch.pulls.all_asked();
            None
        };
        let issues = if self.shows_page(Page::Issues) {
            let idle = !self.issues.on_its_way();
            let (due, next) = self.lists_watch.issues.due(now, look, appears, idle);
            if due {
                self.read_issues_again();
                self.lists_watch.issues.read = Some(now);
            }
            next
        } else {
            self.lists_watch.issues.all_asked();
            None
        };
        [pulls, issues].into_iter().flatten().min()
    }

    /// The server says that pull requests may have changed.
    pub(super) fn pull_list_told(&mut self, told: &Told) {
        if self.pulls.is_told(told) {
            self.lists_watch.pulls.told = true;
        }
    }
}
