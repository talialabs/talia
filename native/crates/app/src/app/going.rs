//! From one thread to another, back and forward.

use super::*;

impl Main {
    pub fn open_thread(&mut self, id: &str) {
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
            .any(|id| Some(id.as_str()) != self.thread_id() && self.view.shell.thread(id).is_some())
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
            if Some(id.as_str()) == self.thread_id() || self.view.shell.thread(&id).is_none() {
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
            self.switch(&id);
            return;
        }
    }

    pub(super) fn switch(&mut self, id: &str) {
        // The field holds an answer: keep it with its question and take the message back.
        self.park();
        let draft = self.draft.text.to_string();
        if let Some(old) = self.selected.take()
            && !draft.is_empty()
        {
            self.drafts.insert(old, draft);
        }
        self.draft
            .replace_text(self.drafts.remove(id).unwrap_or_default());
        self.notice = None;
        self.open.clear();
        self.cards.clear();
        self.advance_at = None;
        self.selected = Some(id.to_owned());
        self.settle_requests();
        self.refold();
        self.act(Action::Open(Some(id.to_owned())));
    }
}
