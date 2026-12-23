//! From one thread to another, back and forward.

use super::*;

impl Main {
    pub fn open_thread(&mut self, id: &str) {
        self.chose_thread();
        self.clear_picks();
        // A side chat is shown beside its thread, as a tab of its panel.
        if let Some(parent) = self.side_parent(id) {
            self.open_thread(&parent);
            self.open_side_chat(id);
            return;
        }
        self.open_alone(id);
    }

    /// Opens `id` in the main view, whatever it is.
    pub(crate) fn open_alone(&mut self, id: &str) {
        if let Some(pane) = self.other_talk() {
            self.in_pane(pane, |main| main.open_alone(id));
            return;
        }
        self.close_page();
        if self.selected.as_deref() == Some(id) {
            self.show_tab_of(id);
            return;
        }
        self.actions_open = false;
        self.action_form = None;
        if self.go_to_other_pane(id) {
            return;
        }
        // A tab beside a conversation is on its thread too, and the way back leads there.
        if let Some(left) = self.thread_id().filter(|left| *left != id) {
            self.past.push(left.to_owned());
            self.ahead.clear();
        }
        self.switch(id);
    }

    /// In a terminal's pane: that of its thread's conversation, where another thread is opened.
    fn other_talk(&self) -> Option<PaneId> {
        self.pane_of(&self.held()?.thread)
    }

    /// Whether there is a thread to go back to, or forward again.
    #[must_use]
    pub fn can_go(&self, back: bool) -> bool {
        let there = if back { &self.past } else { &self.ahead };
        there
            .iter()
            .any(|id| Some(id.as_str()) != self.thread_id() && self.has_thread(id))
    }

    /// To the thread that was open before, or the one gone back from.
    pub fn go(&mut self, back: bool) {
        if let Some(pane) = self.other_talk() {
            self.in_pane(pane, |main| main.go(back));
            return;
        }
        loop {
            let from = if back {
                &mut self.past
            } else {
                &mut self.ahead
            };
            let Some(id) = from.pop() else { return };
            // Threads can have been removed since.
            if Some(id.as_str()) == self.thread_id() || !self.has_thread(&id) {
                continue;
            }
            if let Some(left) = self.thread_id().map(str::to_owned) {
                let to = if back {
                    &mut self.ahead
                } else {
                    &mut self.past
                };
                to.push(left);
            }
            self.close_page();
            if !self.go_to_other_pane(&id) {
                self.switch(&id);
            }
            return;
        }
    }

    /// Listed, or being written.
    fn has_thread(&self, id: &str) -> bool {
        self.view.shell.thread(id).is_some() || self.threads.row(id).is_some()
    }

    /// "Open draft" of a message over the window, which can outlive the draft. A thread that is
    /// in no list takes no words: nothing would lead to them.
    pub(super) fn open_draft(&mut self, id: &str) {
        if self.has_thread(id) {
            self.open_thread(id);
        } else {
            self.say(None, "The draft was discarded.");
        }
    }

    /// Leaves the open thread; what was being written stays with it.
    pub(super) fn put_away(&mut self) {
        self.dictation_leaves();
        // The field holds an answer: keep it with its question and take the message back.
        self.park();
        // A queued message being edited leaves the field with its thread.
        self.swap_queued_edit();
        self.leave_quotes();
        let draft = self.draft_words();
        let old = self.selected.take();
        self.leave_keys(old.as_deref());
        if let Some(confirm) = &self.rewind.confirm
            && Some(&confirm.thread) == old.as_ref()
        {
            self.rewind.confirm = None;
        }
        if let Some(old) = old
            && !draft.is_empty()
        {
            self.drafts.insert(old, draft);
        }
        self.set_draft_words("");
        self.notice = None;
        self.open.clear();
        self.cards.clear();
        self.secrets.clear();
        self.mcp.leave();
        self.handoff_cards.clear();
        self.link_cards.clear();
        self.advance_at = None;
        self.followed.clear();
        if self.is_front() {
            self.threads.menu = None;
        }
    }

    pub(super) fn switch(&mut self, id: &str) {
        if let Some(pane) = self.other_talk() {
            self.in_pane(pane, |main| main.switch(id));
            return;
        }
        self.bring(id, Self::show_tab_of);
    }

    /// The thread is the pane's, behind the new tab that it shows.
    pub(super) fn bring_behind(&mut self, id: &str) {
        self.bring(id, |_, _| ());
    }

    fn bring(&mut self, id: &str, show: impl FnOnce(&mut Self, &str)) {
        self.put_away();
        let kept = self.drafts.remove(id).unwrap_or_default();
        self.set_draft_words(&kept);
        // What may have arrived is said again for as long as its words are here.
        if kept.is_empty() && self.field.pictures.get(id).is_none_or(Vec::is_empty) {
            self.doubts.remove(id);
        }
        self.notice = self.doubts.get(id).cloned();
        self.selected = Some(id.to_owned());
        self.swap_queued_edit();
        self.settle_requests();
        self.refold();
        show(self, id);
        if self.is_front() {
            self.act(Action::Open(self.streamed_thread(id)));
            self.disarm_pulls();
        }
        self.tell_followed();
        self.watch_setup();
        self.load_shown_pull();
    }
}
