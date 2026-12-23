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

/// The wake of the hover card's waits.
pub(crate) const WAKE: WakeKey = WakeKey::new(33);

/// The web's shared tooltip: how long the pointer rests before the card opens, how soon after one
/// closed the next opens at once, and how long the pointer has to get from the row into the card.
const OPEN_AFTER: Millis = 600;
const REOPEN_WITHIN: Millis = 400;
const CLOSE_AFTER: Millis = 100;

/// The hover card of a linked issue.
#[derive(Default)]
struct Card {
    /// The issue under the pointer, or whose card is open.
    issue: Option<String>,
    open: bool,
    /// When a closed card opens, and an open one closes.
    due: Option<Millis>,
    closed: Option<Millis>,
}

#[derive(Default)]
pub struct State {
    /// The threads whose card shows all their issues.
    expanded: HashSet<String>,
    /// The issue a thread is being picked for.
    picking: Option<String>,
    /// What the picker's field holds.
    pub query: TextEdit,
    /// The row Return takes, counted from the top.
    highlighted: usize,
    card: Card,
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
        let card = &self.issue_links.card;
        card.issue.as_deref().filter(|_| card.open)
    }

    /// The pointer came onto the row of an issue. Returns when to look again.
    pub fn point_at_issue(&mut self, issue: &str, now: Millis) -> Option<Millis> {
        let card = &mut self.issue_links.card;
        let same = card.issue.as_deref() == Some(issue);
        let at_once = card.open || card.closed.is_some_and(|at| now - at < REOPEN_WITHIN);
        card.issue = Some(issue.to_owned());
        card.open = (same && card.open) || at_once;
        card.due = (!card.open).then(|| now + OPEN_AFTER);
        card.due
    }

    /// The pointer came into the open card, which stays.
    pub fn point_at_issue_card(&mut self) {
        let card = &mut self.issue_links.card;
        if card.open {
            card.due = None;
        }
    }

    /// The pointer left the row of an issue, or its card. Returns when to look again.
    pub fn leave_issue(&mut self, issue: &str, now: Millis) -> Option<Millis> {
        let card = &mut self.issue_links.card;
        if card.issue.as_deref() != Some(issue) {
            return None;
        }
        if card.open {
            card.due = Some(now + CLOSE_AFTER);
        } else {
            card.issue = None;
            card.due = None;
        }
        card.due
    }

    /// It goes as if none had been up.
    pub(super) fn drop_issue_card(&mut self) {
        self.issue_links.card = Card::default();
    }

    pub fn close_issue_card(&mut self, now: Millis) {
        let card = &mut self.issue_links.card;
        if card.open {
            card.closed = Some(now);
        }
        card.issue = None;
        card.open = false;
        card.due = None;
    }

    /// Opens or closes the card whose wait is over. Returns whether it did, and when to look again.
    pub fn issue_card_tick(&mut self, now: Millis) -> (bool, Option<Millis>) {
        let card = &mut self.issue_links.card;
        match card.due {
            Some(due) if due > now => (false, Some(due)),
            Some(_) if card.open => {
                self.close_issue_card(now);
                (true, None)
            }
            Some(_) => {
                card.open = true;
                card.due = None;
                (true, None)
            }
            None => (false, None),
        }
    }

    /// Asks which thread the issue is to be linked to.
    pub fn pick_issue_thread(&mut self, issue: &str) {
        self.close_issue_menu();
        self.issue_links.picking = Some(issue.to_owned());
        self.issue_links.query.replace_text(String::new());
        self.issue_links.highlighted = 0;
    }

    pub fn stop_picking_thread(&mut self) {
        self.issue_links.picking = None;
    }

    /// The issue a thread is being picked for.
    #[must_use]
    pub fn picking_for(&self) -> Option<&Reference> {
        let issue = self.issue_links.picking.as_ref()?;
        self.issues.opened(issue).map(|opened| &opened.reference)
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

    /// Whether the thread has the issue the picker is for.
    #[must_use]
    pub fn has_picked_issue(&self, thread: &ThreadRow) -> bool {
        let Some(issue) = self.picking_for() else {
            return false;
        };
        let mut links = thread.issues.iter();
        links.any(|link| link.reference().same_issue(issue))
    }

    /// Links the issue to this thread and ends the picking. A thread that has it is not picked.
    pub fn link_picked(&mut self, thread: &str) {
        let Some(issue) = self.issue_links.picking.clone() else {
            return;
        };
        let row = { self.view.shell.threads.iter() }.find(|row| row.id == thread);
        if row.is_none_or(|row| self.has_picked_issue(row)) {
            return;
        }
        self.issue_links.picking = None;
        self.link_issue(&issue, thread, false);
    }
}
