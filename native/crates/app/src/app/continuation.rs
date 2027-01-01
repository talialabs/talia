//! "Resume thread": a stopped run goes on and a held queue is let go, from the round button beside
//! the empty field and from Return in it (`useComposerResume.ts`).

use std::collections::VecDeque;

use rune::Tx;
use serde_json::Value;
use talia_native_client::connection::State as Connection;
use talia_native_client::turns::plan;
use talia_native_client::{Call, catalog, commands};

use super::Main;

/// The button beside an empty field where the thread can be resumed.
pub struct Resume {
    /// It, or a message, is on its way.
    pub busy: bool,
    /// Why it cannot be pressed, as its hint says it.
    pub status: Option<&'static str>,
}

impl Main {
    /// None where the button beside the field has something to send, or there is nothing to go on
    /// with (`showResumeAction`).
    #[must_use]
    pub fn resume_offer(&self) -> Option<Resume> {
        let row = self.thread_row()?;
        let thread = self.thread().filter(|thread| thread.id == row.id)?;
        thread.continuation.as_ref()?;
        if self.missing_folder().is_some() {
            return None;
        }
        let written = !self.draft.text.trim().is_empty()
            || !self.pictures().is_empty()
            || !self.files().is_empty()
            || self.is_awaited(&row.id)
            || self.dictation_can_send();
        if written || self.editing_queued().is_some() {
            return None;
        }
        let busy = self.conversation.resuming.contains(&row.id) || self.message_on_its_way();
        let connected = matches!(self.view.connection, Connection::Connected { .. });
        let status = if !connected {
            Some("Environment disconnected")
        } else if self.session_denies_operate() {
            Some("This connection cannot change threads.")
        } else if let Some(why) = self.keys_block() {
            Some(why)
        } else if let Some(why) = self.open_clone().and_then(|clone| clone.holds_back()) {
            Some(why)
        } else if self.handoff_closes_composer() {
            Some("This thread moves to another machine, or has moved there.")
        } else if self.rewinding() {
            Some("Rewinding conversation")
        } else if busy {
            Some("Submitting message")
        } else {
            None
        };
        Some(Resume { busy, status })
    }

    /// Sends what goes on with the thread, one command after another, the thread's own settings
    /// first. The first refusal ends it and is said on the thread.
    pub fn resume_thread(&mut self, tx: &mut Tx) {
        if self
            .resume_offer()
            .is_none_or(|offer| offer.status.is_some())
        {
            return;
        }
        let Some(row) = self.thread_row().cloned() else {
            return;
        };
        let Some(continuation) = self.thread().and_then(|one| one.continuation.clone()) else {
            return;
        };
        let thread = row.id.clone();
        let mut steps = VecDeque::new();
        if let Some(run) = continuation.run {
            // As before a message: the branch that is checked out, the chosen access, no plan mode.
            if let Some((_, branch)) = self.branches() {
                let id = self.new_id("command");
                steps.push_back(commands::branch(&id, &thread, &branch));
            }
            let (_, access) = self.take_changes(Some(&row));
            if let Some(mode) = access {
                let id = self.new_id("command");
                steps.push_back(commands::access(&id, &thread, mode));
            }
            if row.plan_mode {
                let id = self.new_id("command");
                steps.push_back(plan::leave_plan_mode(&id, &thread));
            }
            let model = catalog::selection(&self.sent_selection(&row));
            let id = self.new_id("command");
            steps.push_back(commands::continuation(&id, &thread, &run, model));
        }
        if continuation.held {
            let id = self.new_id("command");
            steps.push_back(commands::resume_queue(&id, &thread));
        }
        self.notice = None;
        self.doubts.remove(&thread);
        self.conversation.resuming.insert(thread.clone());
        // On its way from here on, so that nobody goes back in the thread between two calls.
        self.message_sent_off(&thread);
        self.stay();
        self.lines.leave(self.pane(), true);
        tx.scroll_to_bottom(self.scroll_key());
        self.resume_step(thread, steps, None);
    }

    /// The next command of a resume, and after the last the thread is free again. `sequence` is
    /// the furthest place in the log that one of them has got.
    fn resume_step(&mut self, thread: String, mut steps: VecDeque<Value>, sequence: Option<i64>) {
        let Some(step) = steps.pop_front() else {
            return self.resume_ended(&thread, sequence);
        };
        self.call(Call::command(step), move |main, answer| match answer {
            Ok(taken) => {
                let sequence = sequence.max(taken["sequence"].as_i64());
                main.resume_step(thread, steps, sequence);
            }
            Err(refusal) => {
                main.resume_ended(&thread, sequence);
                let said = match refusal.text.is_empty() {
                    true => "Could not resume thread.".to_owned(),
                    false => refusal.text,
                };
                main.say(Some(&thread), said);
            }
        });
    }

    fn resume_ended(&mut self, thread: &str, sequence: Option<i64>) {
        self.conversation.resuming.remove(thread);
        self.message_answered(thread, sequence);
    }
}
