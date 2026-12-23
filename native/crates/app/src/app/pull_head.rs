//! What the header of a pull request's page keeps: whether it is scrolled out of sight, and the
//! threads the request is linked from.

use std::collections::HashMap;

use talia_native_client::Call;
use talia_native_client::issues::{self, LinkedThread};

use super::Main;
use super::commits::pulls::Shown;
use super::pages::Page;

#[derive(Default)]
pub struct State {
    /// The page whose header is scrolled out of sight.
    scrolled: Option<String>,
    /// By page.
    linked: HashMap<String, Linked>,
    /// The page whose list of linked threads is open.
    listing: Option<String>,
    tries: u64,
}

/// What `pullRequests.linkedThreads` said of one page.
#[derive(Default)]
struct Linked {
    /// The number of the last asking: an answer to an earlier one is dropped.
    number: u64,
    /// What was read last; it stays while it is asked again.
    threads: Vec<LinkedThread>,
    failed: bool,
}

/// The threads of the list that are linked from it.
pub(crate) struct Threads {
    pub page: String,
    /// The id and the title of each.
    pub threads: Vec<(String, String)>,
    pub failed: bool,
    pub listing: bool,
}

impl Main {
    #[must_use]
    pub(crate) fn pull_head_scrolled(&self) -> bool {
        let scrolled = self.pull_head.scrolled.as_deref();
        scrolled.is_some() && scrolled == self.pull_key().as_deref()
    }

    /// Whether this changed anything.
    pub(crate) fn set_pull_head_scrolled(&mut self, page: &str, scrolled: bool) -> bool {
        let is = self.pull_head.scrolled.as_deref() == Some(page);
        if scrolled == is {
            return false;
        }
        self.pull_head.scrolled = scrolled.then(|| page.to_owned());
        true
    }

    /// Asked with every read of the page: a thread may have taken it up since.
    pub(crate) fn load_pull_threads(&mut self, shown: &Shown) {
        self.pull_head.tries += 1;
        let number = self.pull_head.tries;
        let page = shown.key.clone();
        self.pull_head
            .linked
            .entry(page.clone())
            .or_default()
            .number = number;
        let call = Call::read("pullRequests.linkedThreads", shown.payload.clone());
        self.call(call, move |main, answer| {
            let Some(linked) = main.pull_head.linked.get_mut(&page) else {
                return;
            };
            if linked.number != number {
                return;
            }
            linked.failed = answer.is_err();
            if let Ok(answer) = answer {
                linked.threads = issues::read_linked_threads(&answer);
            }
        });
    }

    /// What the header says of them: on the page of all pull requests, where some are known or
    /// the asking failed.
    pub(crate) fn pull_threads_linked(&self) -> Option<Threads> {
        if self.page() != Some(Page::Pulls) {
            return None;
        }
        let page = self.pull_key()?;
        let linked = self.pull_head.linked.get(&page)?;
        // One that the list does not show cannot be opened from here.
        let threads: Vec<(String, String)> = { linked.threads.iter() }
            .filter_map(|thread| self.view.shell.thread(&thread.id))
            .map(|row| (row.id.clone(), row.title.clone()))
            .collect();
        (!threads.is_empty() || linked.failed).then(|| Threads {
            listing: self.pull_head.listing.as_deref() == Some(page.as_str()),
            failed: linked.failed,
            threads,
            page,
        })
    }

    /// The press on the count: the list, or the asking again where it failed.
    pub(crate) fn press_pull_threads(&mut self, page: &str) {
        let Some(shown) = self.shown_pull().filter(|shown| shown.key == page) else {
            return;
        };
        if self.pull_head.listing.take().is_some() {
            return;
        }
        let linked = self.pull_head.linked.get(page);
        if linked.is_some_and(|linked| linked.failed) {
            self.load_pull_threads(&shown);
        } else {
            self.pull_head.listing = Some(shown.key);
        }
    }

    pub(crate) fn close_pull_threads(&mut self) {
        self.pull_head.listing = None;
    }
}
