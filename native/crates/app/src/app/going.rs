//! From one thread to another, back and forward.

use super::*;

impl Main {
    pub fn open_thread(&mut self, id: &str) {
        self.chose_thread();
        // A side chat is shown beside its thread, as a tab of its panel.
        if let Some(parent) = self.side_parent(id) {
            self.open_thread(&parent);
            self.open_side_chat(id);
            return;
        }
        self.close_page();
        if self.thread_id() == Some(id) {
            return;
        }
        self.actions_open = false;
        self.action_form = None;
        if let Some(left) = &self.selected {
            self.past.push(left.clone());
            self.ahead.clear();
        }
        self.switch(id);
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
            if let Some(left) = self.selected.clone() {
                let to = if back {
                    &mut self.ahead
                } else {
                    &mut self.past
                };
                to.push(left);
            }
            self.close_page();
            self.switch(&id);
            return;
        }
    }

    /// Listed, or being written.
    fn has_thread(&self, id: &str) -> bool {
        self.view.shell.thread(id).is_some() || self.threads.row(id).is_some()
    }

    pub(super) fn switch(&mut self, id: &str) {
        self.dictation_leaves();
        // The field holds an answer: keep it with its question and take the message back.
        self.park();
        // A queued message being edited leaves the field with its thread.
        self.swap_queued_edit();
        self.leave_quotes();
        if self.thread_id() != Some(id) {
            self.forget_runs();
        }
        let draft = self.draft_words();
        if let Some(old) = self.selected.take()
            && !draft.is_empty()
        {
            self.drafts.insert(old, draft);
        }
        let kept = self.drafts.remove(id).unwrap_or_default();
        self.set_draft_words(&kept);
        // What may have arrived is said again for as long as its words are here.
        if kept.is_empty() && self.field.pictures.get(id).is_none_or(Vec::is_empty) {
            self.doubts.remove(id);
        }
        self.notice = self.doubts.get(id).cloned();
        self.open.clear();
        self.cards.clear();
        self.rewind.confirm = None;
        self.advance_at = None;
        self.selected = Some(id.to_owned());
        self.swap_queued_edit();
        self.settle_requests();
        self.refold();
        self.threads.menu = None;
        self.act(Action::Open(self.streamed_thread(id)));
        self.watch_setup();
        self.disarm_pulls();
        self.load_shown_pull();
    }
}
