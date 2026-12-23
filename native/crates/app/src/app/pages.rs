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
    Pulls,
    /// What a new tab shows. It is not opened: it is there while that tab is.
    NewTab,
    Workflows,
}

#[derive(Default)]
pub struct State {
    pub(super) open: Option<Page>,
}

impl Main {
    /// The page that is open in the thread's place.
    #[must_use]
    pub fn page(&self) -> Option<Page> {
        { self.pages.open }.or_else(|| self.on_new_tab().then_some(Page::NewTab))
    }

    pub fn open_page(&mut self, page: Page) {
        self.actions_open = false;
        self.threads.menu = None;
        self.close_issue_menu();
        // What is in front of the user changes: no merge waits to be confirmed any more.
        self.disarm_pulls();
        self.pages.open = Some(page);
        match page {
            // `open_usage` asks for its numbers itself: it is told what time it is.
            Page::Usage | Page::NewTab => {}
            Page::Issues => self.issues_opened(),
            Page::Pulls => self.pulls_opened(),
            // Followed by `sync_workflows`, which also stops when it is left.
            Page::Workflows => {}
        }
        self.sync_workflows();
    }

    /// Puts back the page that something else has closed on its way.
    pub(super) fn show_page_again(&mut self, page: Option<Page>) {
        self.pages.open = page;
        self.sync_workflows();
    }

    /// Back to the thread.
    pub fn close_page(&mut self) {
        self.close_issue_menu();
        let pulls = self.pages.open == Some(Page::Pulls);
        if self.pages.open.is_some() {
            self.disarm_pulls();
        }
        self.pages.open = None;
        self.sync_workflows();
        if pulls {
            // The thread's own, in case it was chosen while the page was there.
            self.load_shown_pull();
        }
    }
}
