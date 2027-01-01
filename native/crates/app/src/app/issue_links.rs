//! The issues a thread is linked to: how much of them the details card shows, and the picking of a
//! thread to link an issue to.

use std::cmp::Reverse;
use std::collections::HashSet;
use std::sync::Arc;

use rune::{TextEdit, WakeKey};
use talia_native_client::find::fold;
use talia_native_client::issues::Reference;
use talia_native_client::shell::ThreadRow;
use talia_native_client::time::Millis;

use super::Main;
use super::pages::Page;
use super::rest::Rest;
use super::thread_pulls::pull_of;

/// The wake of the hover card's waits.
pub(crate) const WAKE: WakeKey = WakeKey::new(33);

struct Picking {
    what: Picked,
    from: Origin,
}

enum Picked {
    /// An issue, by id.
    Issue(String),
    /// A pull request, by its address.
    Pull(String),
}

/// What was in front of the person when a thread was asked for.
#[derive(PartialEq)]
struct Origin {
    page: Option<Page>,
    thread: Option<String>,
    /// The issue that is chosen on that page, or the pull request that is shown.
    subject: Option<String>,
}

#[derive(Default)]
pub struct State {
    /// The threads whose card shows all their issues.
    expanded: HashSet<String>,
    /// What a thread is being picked for.
    picking: Option<Picking>,
    /// What the picker's field holds.
    pub query: TextEdit,
    /// The row Return takes, counted from the top.
    highlighted: usize,
    /// The hover card of a linked issue.
    card: Rest,
}

impl Main {
    #[must_use]
    pub fn issues_expanded(&self) -> bool {
        let open = self.thread_id();
        open.is_some_and(|id| self.issue_links.expanded.contains(id))
    }

    pub fn toggle_issues_expanded(&mut self) {
        let Some(id) = self.thread_id().map(str::to_owned) else {
            return;
        };
        if !self.issue_links.expanded.remove(&id) {
            self.issue_links.expanded.insert(id);
        }
    }

    /// The issue whose hover card is open.
    #[must_use]
    pub fn issue_card(&self) -> Option<&str> {
        self.issue_links.card.shown()
    }

    /// The pointer came onto the row of an issue. Returns when to look again.
    pub fn point_at_issue(&mut self, issue: &str, now: Millis) -> Option<Millis> {
        self.issue_links.card.point(issue, now)
    }

    /// The pointer came into the open card, which stays.
    pub fn point_at_issue_card(&mut self) {
        self.issue_links.card.stay();
    }

    /// The pointer left the row of an issue, or its card. Returns when to look again.
    pub fn leave_issue(&mut self, issue: &str, now: Millis) -> Option<Millis> {
        self.issue_links.card.leave(issue, now)
    }

    /// It goes as if none had been up.
    pub(super) fn drop_issue_card(&mut self) {
        self.issue_links.card = Rest::default();
    }

    pub fn close_issue_card(&mut self, now: Millis) {
        self.issue_links.card.close(now);
    }

    /// Opens or closes the card whose wait is over. Returns whether it did, and when to look again.
    pub fn issue_card_tick(&mut self, now: Millis) -> (bool, Option<Millis>) {
        self.issue_links.card.tick(now)
    }

    /// Asks which thread the issue is to be linked to.
    pub fn pick_issue_thread(&mut self, issue: &str) {
        self.close_issue_menu();
        self.pick_thread(Picked::Issue(issue.to_owned()));
    }

    /// Asks which thread the pull request at `address` is to be linked to.
    pub(crate) fn pick_pull_thread(&mut self, address: &str) {
        self.pick_thread(Picked::Pull(address.to_owned()));
    }

    fn pick_thread(&mut self, what: Picked) {
        let from = self.link_origin();
        self.issue_links.picking = Some(Picking { what, from });
        self.issue_links.query.replace_text(String::new());
        self.issue_links.highlighted = 0;
    }

    pub fn stop_picking_thread(&mut self) {
        self.issue_links.picking = None;
    }

    fn link_origin(&self) -> Origin {
        let page = self.page();
        Origin {
            page,
            thread: self.thread_id().map(str::to_owned),
            subject: match page {
                Some(Page::Issues) => self.issues.selected().map(str::to_owned),
                _ => self.pull_key(),
            },
        }
    }

    /// What a thread is being picked for, while the issue or pull request it was asked from is in
    /// front. Elsewhere the question waits.
    fn picks_thread_for(&self) -> Option<&Picked> {
        let picking = self.issue_links.picking.as_ref()?;
        (picking.from == self.link_origin()).then_some(&picking.what)
    }

    /// The issue a thread is being picked for.
    #[must_use]
    pub fn picking_for(&self) -> Option<&Reference> {
        let Some(Picked::Issue(issue)) = self.picks_thread_for() else {
            return None;
        };
        self.issues.opened(issue).map(|opened| &opened.reference)
    }

    /// The address of the pull request a thread is being picked for.
    #[must_use]
    pub(crate) fn picking_for_pull(&self) -> Option<&str> {
        match self.picks_thread_for() {
            Some(Picked::Pull(address)) => Some(address),
            _ => None,
        }
    }

    /// The threads the picker offers: those with the words in their title or their project's name,
    /// the newest first.
    #[must_use]
    pub fn link_candidates(&self) -> Vec<Arc<ThreadRow>> {
        let query = fold(self.issue_links.query.text.trim());
        let mut threads: Vec<Arc<ThreadRow>> = { self.view.shell.threads.iter() }
            .filter(|row| row.listed)
            .filter(|row| fold(&format!("{} {}", row.title, row.project)).contains(&query))
            .cloned()
            .collect();
        threads.sort_by_key(|row| Reverse(row.at));
        threads
    }

    /// The row Return takes, of `count`.
    #[must_use]
    pub fn link_highlighted(&self, count: usize) -> usize {
        self.issue_links.highlighted.min(count.saturating_sub(1))
    }

    /// The picker's words changed.
    pub fn link_query_typed(&mut self) {
        self.issue_links.highlighted = 0;
    }

    /// Down or up in the picker, around the end. Returns the row now highlighted.
    pub fn move_link_highlight(&mut self, down: bool) -> usize {
        let count = self.link_candidates().len().max(1);
        let step = if down { 1 } else { count - 1 };
        self.issue_links.highlighted = (self.link_highlighted(count) + step) % count;
        self.issue_links.highlighted
    }

    /// The pointer moved on a row of the picker.
    pub(crate) fn point_at_link(&mut self, at: usize) {
        self.issue_links.highlighted = at;
    }

    /// Whether the thread has what the picker is for.
    #[must_use]
    pub fn holds_picked(&self, thread: &ThreadRow) -> bool {
        if let Some(address) = self.picking_for_pull() {
            return pull_of(&thread.pulls, address).is_some();
        }
        let Some(issue) = self.picking_for() else {
            return false;
        };
        let mut links = thread.issues.iter();
        links.any(|link| link.reference().same_issue(issue))
    }

    /// Links what is picked for to this thread and ends the picking. A thread that has it is not
    /// picked.
    pub fn link_picked(&mut self, thread: &str) {
        let row = { self.view.shell.threads.iter() }.find(|row| row.id == thread);
        if self.picks_thread_for().is_none() || row.is_none_or(|row| self.holds_picked(row)) {
            return;
        }
        match self.issue_links.picking.take().map(|one| one.what) {
            Some(Picked::Issue(issue)) => self.link_issue(&issue, thread, false),
            Some(Picked::Pull(address)) => self.link_pull_to(thread, &address),
            None => {}
        }
    }
}
