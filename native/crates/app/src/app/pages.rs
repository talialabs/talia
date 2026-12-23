//! The pages that take the place of the thread, and which one is open: the state, and what changes it.
//!
//! A new page: a variant of [`Page`], an arm in each `match` of `pages_view.rs`, and its entry in
//! `pages_view::ENTRIES` once the page works. Choosing a thread closes it (`going.rs`).

use super::*;

/// A page that exists.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    Usage,
    Issues,
    Workflows,
}

#[derive(Default)]
pub struct State {
    open: Option<Page>,
}

impl Main {
    /// The page that is open in the thread's place.
    #[must_use]
    pub fn page(&self) -> Option<Page> {
        self.pages.open
    }

    pub fn open_page(&mut self, page: Page) {
        self.actions_open = false;
        self.threads.menu = None;
        self.pages.open = Some(page);
        match page {
            // `open_usage` asks for its numbers itself: it is told what time it is.
            Page::Usage => {}
            Page::Issues => self.issues_opened(),
            // Followed by `sync_workflows`, which also stops when it is left.
            Page::Workflows => {}
        }
        self.sync_workflows();
    }

    /// Back to the thread.
    pub fn close_page(&mut self) {
        self.pages.open = None;
        self.sync_workflows();
    }
}
