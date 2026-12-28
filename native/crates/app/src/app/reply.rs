//! "Reply to this response" (`replyToResponse`, `replyTo` of the composer's draft): which answer
//! the next message of a thread answers.

use serde_json::Value;
use talia_native_client::reply::{self, Answer, Subagent};
use talia_native_client::thread::{Item, Kind};

use super::Main;
use super::notices::Notice;

/// The Markdown of what an answer said, if it said anything.
fn said(item: &Item) -> Option<String> {
    let (Kind::Assistant { text, .. } | Kind::SentMessage(text)) = &item.kind else {
        return None;
    };
    let text = talia_native_client::directives::shown(text);
    (!text.trim().is_empty()).then(|| text.into_owned())
}

impl Main {
    /// Whether this row's answer has the button: one of the open thread that said something.
    pub(crate) fn reply_offered(&self, item: &Item) -> bool {
        item.quoted_as().is_some()
            && said(item).is_some()
            && self
                .thread()
                .is_some_and(|thread| thread.items.iter().any(|one| one.id == item.id))
    }

    /// The reply that waits in the bar over the field. None while the field holds a queued
    /// message's words.
    #[must_use]
    pub fn pending_reply(&self) -> Option<&Value> {
        if self.editing_queued().is_some() {
            return None;
        }
        self.thread_id().and_then(|id| self.field.replies.get(id))
    }

    pub fn cancel_reply(&mut self) {
        if let Some(id) = self.thread_id().map(str::to_owned) {
            self.field.replies.remove(&id);
        }
    }

    /// The words as they are sent: with the pending reply in front, whose record is then one of
    /// those that the words link to. The bar goes.
    pub(super) fn take_reply(&mut self, thread: &str, words: String) -> String {
        match self.field.replies.remove(thread) {
            Some(record) => {
                let led = reply::led(&words, &record);
                self.keep_records(vec![record]);
                led
            }
            None => words,
        }
    }

    /// The next message answers this one. False where the field cannot take it, which is said.
    pub fn reply_to(&mut self, item: &str) -> bool {
        // An open question owns the field, and its answer would not carry the reply.
        if self.question().is_some() || self.rewinding() || self.editing_queued().is_some() {
            let why = "Try replying after the connection or pending input is resolved.";
            self.notify(Notice::warning("The composer is not ready").text(why));
            return false;
        }
        let Some((thread, record)) = self.reply_record(item) else {
            return false;
        };
        self.field.replies.insert(thread, record);
        true
    }

    fn reply_record(&self, item: &str) -> Option<(String, Value)> {
        let thread = self.thread()?;
        let at = thread.items.iter().position(|one| one.id == item)?;
        let answer = &thread.items[at];
        let words = said(answer)?;
        let answer = Answer {
            environment: &self.quotes.environment,
            thread: &thread.id,
            message: answer.quoted_as()?,
            item: &answer.id,
            words: &words,
        };
        let record = reply::record(&answer, &self.reported(at))?;
        Some((thread.id.clone(), record))
    }

    /// The subagents whose results the answer at this place reported on: a result reaches the
    /// thread as a notice, or as a message of the subagent's thread, just before the answer
    /// (`readResponseSubagents`).
    fn reported(&self, at: usize) -> Vec<Subagent> {
        let Some(thread) = self.thread() else {
            return Vec::new();
        };
        let input = |item: &Item| matches!(item.kind, Kind::User { .. } | Kind::Wake(_));
        let inputs = thread.items[..at]
            .iter()
            .rev()
            .skip_while(|item| !input(item))
            .take_while(|item| input(item));
        let records = &thread.subagents;
        let mut found: Vec<Subagent> = Vec::new();
        let mut add = |id: Option<&str>, child: Option<&str>| {
            let record = records.iter().find(|one| {
                id.is_some_and(|id| one.id == id)
                    || child.is_some() && one.child_thread_id.as_deref() == child
            });
            let remote = record.and_then(|one| one.remote_child.as_ref());
            let local = record.and_then(|one| one.child_thread_id.as_deref());
            let Some(child) = child.or(local).or(remote.map(|one| one.thread_id.as_str())) else {
                return;
            };
            let environment =
                (remote.filter(|_| local.is_none())).map(|one| one.environment_id.clone());
            if found
                .iter()
                .any(|one| one.thread == child && one.environment == environment)
            {
                return;
            }
            let title = { record.and_then(|one| one.title.as_deref()) }
                .map(str::trim)
                .filter(|title| !title.is_empty())
                .or_else(|| {
                    let row = self.view.shell.thread(child);
                    row.map(|row| row.title.trim())
                        .filter(|one| !one.is_empty())
                });
            found.push(Subagent {
                thread: child.to_owned(),
                title: title.unwrap_or("Agent").to_owned(),
                environment,
            });
        };
        for item in inputs {
            match &item.kind {
                Kind::Wake(wake) => {
                    if wake.child.is_some() {
                        add(None, wake.child.as_deref());
                    }
                    for task in wake.tasks.iter().flatten() {
                        add(Some(task), None);
                    }
                }
                // A sender counts only as this thread's subagent: a child's first message comes
                // from its parent.
                Kind::User { author, .. } => {
                    if let talia_native_client::events::Author::Agent(sender) = author
                        && let Some(sender) = sender.thread.as_deref()
                        && records
                            .iter()
                            .any(|one| one.child_thread_id.as_deref() == Some(sender))
                    {
                        add(None, Some(sender));
                    }
                }
                _ => {}
            }
        }
        found
    }
}
