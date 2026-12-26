//! The rows at the top of a pull request's page: which are open, and whether the list has read
//! something newer of its checks than the page shows.

use std::collections::{HashMap, HashSet};

use talia_native_client::commits::pulls::Check;
use talia_native_client::pull_checks;
use talia_native_client::pull_list::Entry;
use talia_native_client::pullwork::{self, Subject};
use talia_native_client::time::millis;

use super::Main;

fn at(updated: &str) -> i64 {
    millis(updated).unwrap_or_default()
}

/// One of the rows that say what decides whether it can be merged.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Part {
    Checks,
    Reviews,
    Conflicts,
}

/// A run of the checks, as a press names it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Run {
    name: String,
    url: Option<String>,
}

impl Run {
    #[must_use]
    pub fn of(check: &Check) -> Self {
        Self {
            name: check.name.clone(),
            url: check.url.clone(),
        }
    }
}

#[derive(Default)]
pub struct State {
    /// By page.
    open: HashSet<(String, Part)>,
    /// Counts the answers of the list and of the pages, to tell which is the newer.
    answers: u64,
    /// By page: when its pull request was read.
    read: HashMap<String, u64>,
    /// The page whose list of the ways of merging is open.
    methods: Option<String>,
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

    /// Whether the ways of merging are listed on the shown page.
    #[must_use]
    pub fn pull_methods_open(&self) -> bool {
        let open = self.pull_checks.methods.as_deref();
        open.is_some() && self.pull_key().as_deref() == open
    }

    pub fn toggle_pull_methods(&mut self, page: &str) {
        let open = self.pull_methods_open();
        self.pull_checks.methods = (!open).then(|| page.to_owned());
    }

    /// True when it was open.
    pub fn close_pull_methods(&mut self) -> bool {
        self.pull_checks.methods.take().is_some()
    }

    pub(crate) fn pull_checks_read(&mut self, key: &str) {
        let stamp = self.pull_checks.stamp();
        self.pull_checks.read.insert(key.to_owned(), stamp);
    }

    /// "Fix" on a failing run: the task goes into the message of the thread beside the page,
    /// else into a new one on the request's own checkout, to be read over and sent. `run` names
    /// the line that was pressed, so that a newer read cannot put another under the press.
    pub fn fix_pull_check(&mut self, page: &str, run: &Run) {
        let Some(shown) = self.shown_pull().filter(|shown| shown.key == page) else {
            return;
        };
        let Some(detail) = self.pull_page().and_then(|page| page.detail.as_ref()) else {
            return;
        };
        let Some(check) = detail
            .checks
            .iter()
            .find(|check| Run::of(check) == *run && pull_checks::failed(check))
        else {
            return;
        };
        let here = self.hands_off();
        let prompt = pull_checks::fix_prompt(&detail.url, check, here);
        let record = pullwork::context_record(&Subject::of(detail, shown.number));
        if !here {
            let url = detail.url.clone();
            self.hand_to_checkout(&shown, &url, prompt, vec![record]);
        } else if let Some(thread) = self.thread_id().map(str::to_owned) {
            self.write_for_thread(
                &thread,
                &prompt,
                vec![record],
                "Added to the composer",
                "The task is in the composer. Read it over, then send.",
            );
        }
    }

    /// The shown pull request's row in the list, of the newest read that has it, with when that
    /// was: by the host's date, then by which answer came last.
    pub(crate) fn pull_listed(&self) -> Option<(u64, &Entry)> {
        let shown = self.shown_pull()?;
        let of = |key: &str| shown.payload[key].as_str().unwrap_or_default();
        { self.pulls.listed() }
            .filter(|(_, entry)| {
                entry.project_id == of("projectId")
                    && entry.number == shown.number
                    && entry.repository.eq_ignore_ascii_case(of("repository"))
                    && shown.payload["host"]
                        .as_str()
                        .is_none_or(|host| entry.host.eq_ignore_ascii_case(host))
            })
            .max_by_key(|(stamp, entry)| (at(&entry.updated_at), *stamp))
    }

    /// What a read of the list newer than the page's own says of the shown pull request's
    /// checks.
    #[must_use]
    pub fn pull_listed_checks(&self) -> Option<String> {
        let key = self.shown_pull()?.key;
        let detail = self.pull_page()?.detail.as_ref()?;
        let read = self.pull_checks.read.get(&key).copied()?;
        let (stamp, entry) = self.pull_listed()?;
        let page = at(detail.updated_at.as_deref()?);
        let listed = at(&entry.updated_at);
        let newer = listed > page || listed == page && stamp > read;
        newer.then(|| entry.checks_state.clone()).flatten()
    }
}
