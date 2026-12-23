//! The message being written: sent, taken back, stopped.

use super::*;

impl Main {
    /// What the button beside the field does: the next question, or the message.
    /// Puts a message that did not arrive back into its thread's field.
    pub(super) fn put_back(&mut self, thread: &str, text: String) {
        let here = self.thread_id() == Some(thread);
        if here && let Some(kept) = self.kept_while_editing() {
            // The field holds a queued message's words: it goes back with the thread's own.
            *kept = if kept.is_empty() {
                text
            } else {
                format!("{text}\n\n{kept}")
            };
        } else if !here {
            self.drafts.insert(thread.to_owned(), text);
        } else if self.draft.text.is_empty() {
            self.draft.replace_text(text);
        } else {
            // What was typed since stays.
            let both = format!("{text}\n\n{}", self.draft.text);
            self.draft.replace_text(both);
        }
    }

    pub fn send(&mut self, tx: &mut Tx) {
        self.send_as(tx, false);
    }

    /// `queue` has the message wait for the running turn to end.
    pub fn send_as(&mut self, tx: &mut Tx, queue: bool) {
        if self.asking.is_some() {
            self.advance();
            return;
        }
        if self.editing_queued().is_some() {
            self.save_queued_edit();
            return;
        }
        let text = self.draft.text.trim().to_owned();
        let Some(thread) = self.thread_id().map(str::to_owned) else {
            return;
        };
        let attached = !self.pictures().is_empty() || !self.files().is_empty();
        // A message waits until the server has its files.
        if text.is_empty() && !attached || !self.files_ready() {
            return;
        }
        // Nothing works in a folder whose repository is not there yet.
        if self.open_clone().is_some() {
            return;
        }
        if self.new_draft().is_some() {
            self.launch(tx);
            return;
        }
        // Another `TextEdit` would lose the keyboard's focus.
        self.draft.replace_text("");
        self.notice = None;
        tx.scroll_to_bottom(SCROLL);
        // A message while approvals wait declines them, as in the web app.
        let waiting: Vec<(String, Reply)> = self
            .approvals()
            .filter(|approval| approval.waiting.reply != Reply::Lost)
            .map(|approval| (approval.request.clone(), approval.waiting.reply))
            .collect();
        if let Some((request, Reply::LiveFeedback)) = waiting.first()
            && !attached
        {
            let request = request.clone();
            self.decide_with(&request, Decision::Decline, Some(text));
            return;
        }
        for (request, _) in waiting {
            self.decide(&request, Decision::Decline);
        }
        let row = self.view.shell.thread(&thread).cloned();
        let (model, access) = self.take_changes(row.as_deref());
        let message = Outgoing {
            leave_plan: row.as_ref().is_some_and(|row| row.plan_mode),
            text,
            queue,
            pictures: self.field.take(&thread),
            files: self.take_files(&thread),
            model,
            access,
        };
        self.act(Action::Send { thread, message });
    }

    pub(super) fn append_to_draft(&mut self, typed: &str) {
        if typed.trim().is_empty() {
            return;
        }
        let draft = self.draft.text.trim_end().to_owned();
        self.draft.replace_text(if draft.is_empty() {
            typed.to_owned()
        } else {
            format!("{draft}\n\n{typed}")
        });
    }

    pub fn stop(&mut self) {
        if let Some(thread) = self.thread_id().map(str::to_owned) {
            self.act(Action::Stop { thread });
        }
    }
}
