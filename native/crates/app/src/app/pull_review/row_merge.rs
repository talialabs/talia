//! "Merge" of a row that is ready to be: the first press asks, a second one while it asks merges
//! (`PullRequestNeedAction`).

use talia_native_client::pull_list::Entry;
use talia_native_client::time::Millis;

use super::super::Main;

/// How long it asks.
const ASKS_FOR: Millis = 3_000;

impl Main {
    /// Since when this row's "Merge" asks to be pressed again.
    #[must_use]
    pub(crate) fn row_merge_asked(&self, key: &str) -> Option<Millis> {
        let asked = self.pull_review.merge_asked.as_ref();
        asked.filter(|(of, _)| of == key).map(|(_, at)| *at)
    }

    pub(crate) fn merge_row(&mut self, entry: &Entry, now: Millis) {
        let key = entry.key();
        if !self.pull_may_write() || self.pull_review.running(&key).is_some() {
            return;
        }
        let asking = { self.row_merge_asked(&key) }.is_some_and(|at| now < at + ASKS_FOR);
        self.disarm_pulls();
        if asking {
            self.quick(entry, "merge", now, true);
        } else {
            self.note_time(now);
            self.pull_review.merge_asked = Some((key, now));
        }
    }

    pub(crate) fn disarm_row_merge(&mut self) -> bool {
        self.pull_review.merge_asked.take().is_some()
    }

    pub(in crate::app) fn row_merge_tick(&mut self, now: Millis) -> bool {
        let over = { self.row_merge_changes_at() }.is_some_and(|at| at <= now);
        over && self.disarm_row_merge()
    }

    pub(in crate::app) fn row_merge_changes_at(&self) -> Option<Millis> {
        { self.pull_review.merge_asked.as_ref() }.map(|(_, at)| at + ASKS_FOR)
    }
}
