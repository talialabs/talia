//! The rows at the top of a pull request's page: which are open, and whether the list has read
//! something newer of its checks than the page shows.

use std::collections::{HashMap, HashSet};

use talia_native_client::time::millis;

use super::Main;

/// One of the rows that say what decides whether it can be merged.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Part {
    Checks,
    Reviews,
    Conflicts,
}

#[derive(Default)]
pub struct State {
    /// By page.
    open: HashSet<(String, Part)>,
    /// Counts the answers of the list and of the pages, to tell which is the newer.
    answers: u64,
    /// By page: when its pull request was read.
    read: HashMap<String, u64>,
}

impl State {
    pub(crate) fn stamp(&mut self) -> u64 {
        self.answers += 1;
        self.answers
    }
}

impl Main {
    /// Whether the row of the shown page is unfolded.
    #[must_use]
    pub fn pull_part_open(&self, part: Part) -> bool {
        self.pull_key()
            .is_some_and(|page| self.pull_checks.open.contains(&(page, part)))
    }

    /// Unfolds or folds a row of the page a press was drawn for.
    pub fn toggle_pull_part(&mut self, page: &str, part: Part) {
        let held = (page.to_owned(), part);
        if !self.pull_checks.open.remove(&held) {
            self.pull_checks.open.insert(held);
        }
    }

    pub(crate) fn pull_checks_read(&mut self, key: &str) {
        let stamp = self.pull_checks.stamp();
        self.pull_checks.read.insert(key.to_owned(), stamp);
    }

    /// What a read of the list newer than the page's own says of the shown pull request's
    /// checks: by the host's date, then by which answer came last.
    #[must_use]
    pub fn pull_listed_checks(&self) -> Option<String> {
        let shown = self.shown_pull()?;
        let detail = self.pull_page()?.detail.as_ref()?;
        let read = self.pull_checks.read.get(&shown.key).copied()?;
        let of = |key: &str| shown.payload[key].as_str().unwrap_or_default();
        let at = |updated: &str| millis(updated).unwrap_or_default();
        let (stamp, entry) = { self.pulls.listed() }
            .filter(|(_, entry)| {
                entry.project_id == of("projectId")
                    && entry.number == shown.number
                    && entry.repository.eq_ignore_ascii_case(of("repository"))
                    && shown.payload["host"]
                        .as_str()
                        .is_none_or(|host| entry.host.eq_ignore_ascii_case(host))
            })
            .max_by_key(|(stamp, entry)| (at(&entry.updated_at), *stamp))?;
        let page = at(detail.updated_at.as_deref()?);
        let listed = at(&entry.updated_at);
        let newer = listed > page || listed == page && stamp > read;
        newer.then(|| entry.checks_state.clone()).flatten()
    }
}
