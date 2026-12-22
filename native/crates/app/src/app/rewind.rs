//! Editing an earlier message and going back to it: the state, and what changes it. What decides is
//! in the client's `rewind`; here it is asked, carried out, and the message put back.
//!
//! The order matters: the message's text and attachments are in hand before the server is asked to
//! throw it away, and they go into the field only when the thread shows that it did.

use std::collections::HashMap;
use std::sync::Arc;

use serde_json::Value;
use talia_native_client::attached::{self, Source};
use talia_native_client::rewind::{self, Carried, Conditions, Outcome, Watch};
use talia_native_client::send::{MOST_PICTURES, Picture};
use talia_native_client::thread::{Kind, RunStatus};
use talia_native_client::time::Millis;
use talia_native_client::{Call, NOT_REACHED, Refusal};

use super::{Connection, Main};

/// The confirmation that is shown.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Confirm {
    pub thread: String,
    pub item: String,
    /// The turn that the thread goes back to.
    pub turn: u32,
}

/// The message that is to come back.
struct Message {
    text: String,
    attachments: Vec<Carried>,
    /// The bytes of each, as they arrive.
    got: Vec<Option<Arc<[u8]>>>,
}

struct Sent {
    watch: Watch,
    /// The server has answered the command, or may have.
    accepted: bool,
    /// Set at the first look at the clock.
    deadline: Option<Millis>,
    /// The app has said that it took too long, or that the server did not answer. If the thread
    /// still turns out to have gone back, the message comes back all the same.
    given_up: bool,
}

struct Pending {
    turn: u32,
    restore_files: bool,
    message: Message,
    /// None while the attachments are got.
    sent: Option<Sent>,
}

#[derive(Default)]
pub struct State {
    pub confirm: Option<Confirm>,
    pending: HashMap<String, Pending>,
    /// Failures of threads that were not open.
    errors: HashMap<String, String>,
    /// The field is to have the keys.
    focus: bool,
}

impl Main {
    /// Whether the open thread is being rewound: nothing is sent into it meanwhile.
    #[must_use]
    pub fn rewinding(&self) -> bool {
        let pending = self.thread_id().and_then(|id| self.rewind.pending.get(id));
        pending.is_some_and(|pending| !pending.sent.as_ref().is_some_and(|sent| sent.given_up))
    }

    fn turn_runs(&self) -> bool {
        let listed = self.thread_row().is_some_and(|row| row.state.is_running());
        let running = self.thread().is_some_and(|thread| {
            let mut runs = thread.runs.iter();
            runs.any(|run| run.status == RunStatus::Running)
        });
        listed || running
    }

    fn rewind_supported(&self) -> bool {
        self.thread().is_some_and(|thread| {
            let instance = rewind::instance(&thread.rewind);
            rewind::supported(self.settings.config().value(), instance)
        })
    }

    /// The button under a sent message: none when it cannot be edited, else whether it is off for
    /// the moment.
    #[must_use]
    pub fn rewind_button(&self, item: &str) -> Option<bool> {
        let thread = self.thread()?;
        thread.rewind.targets.get(item)?;
        self.rewind_supported()
            .then(|| self.turn_runs() || self.rewinding())
    }

    fn rewind_refusal(&self, busy: bool) -> Option<String> {
        rewind::refusal(Conditions {
            supported: self.rewind_supported(),
            connected: matches!(self.view.connection, Connection::Connected { .. }),
            environment: &self.environment,
            busy,
        })
    }

    /// Shows a failure where it belongs: now, or when the thread is open again.
    fn rewind_failed(&mut self, thread: &str, why: String) {
        if self.thread_id() == Some(thread) {
            self.notice = Some(why);
        } else {
            self.rewind.errors.insert(thread.to_owned(), why);
        }
    }

    /// "Edit from here" was pressed.
    pub fn ask_rewind(&mut self, item: &str) {
        let Some(thread) = self.thread_id().map(str::to_owned) else {
            return;
        };
        let Some(&turn) = self
            .thread()
            .and_then(|open| open.rewind.targets.get(item))
        else {
            return;
        };
        if let Some(why) = self.rewind_refusal(self.turn_runs() || self.rewinding()) {
            self.notice = Some(why);
            return;
        }
        self.rewind.confirm = Some(Confirm {
            thread,
            item: item.to_owned(),
            turn,
        });
    }

    /// The confirmation of the open thread, and whether the files can go back too.
    #[must_use]
    pub fn rewind_question(&self) -> Option<bool> {
        let confirm = self.rewind.confirm.as_ref()?;
        let open = self.thread()?;
        (confirm.thread == open.id).then(|| {
            let worktree = self.thread_row().is_some_and(|row| row.worktree);
            rewind::mark_for(&open.rewind, confirm.turn)
                .is_some_and(|mark| rewind::restores_files(mark, worktree))
        })
    }

    pub fn cancel_rewind(&mut self) {
        self.rewind.confirm = None;
    }

    /// The answer to the confirmation. Everything is looked at again: time has passed.
    pub fn confirm_rewind(&mut self, restore_files: bool) {
        let Some(restores) = self.rewind_question() else {
            return;
        };
        if restore_files && !restores {
            return;
        }
        let Some(confirm) = self.rewind.confirm.take() else {
            return;
        };
        let thread = confirm.thread.clone();
        match self.rewind_of(&confirm, restore_files) {
            Ok(pending) => {
                self.notice = None;
                let attachments = pending.message.attachments.clone();
                self.rewind.pending.insert(thread.clone(), pending);
                if attachments.is_empty() {
                    self.dispatch_rewind(&thread);
                }
                for (index, attachment) in attachments.into_iter().enumerate() {
                    self.get_carried(thread.clone(), index, attachment);
                }
            }
            Err(why) => self.notice = Some(why),
        }
        self.refold();
    }

    /// What a confirmed rewind starts with, or why it does not.
    fn rewind_of(&self, confirm: &Confirm, restore_files: bool) -> Result<Pending, String> {
        if let Some(why) = self.rewind_refusal(self.turn_runs() || self.rewinding()) {
            return Err(why);
        }
        let changed = || rewind::CHANGED.to_owned();
        let open = self.thread().ok_or_else(changed)?;
        if open.rewind.targets.get(&confirm.item) != Some(&confirm.turn)
            || rewind::watch(&open.rewind, "", confirm.turn).is_none()
        {
            return Err(changed());
        }
        let mut items = open.items.iter();
        let item = items.find(|item| item.id == confirm.item);
        let Some(Kind::User {
            text,
            attachments,
            context,
            ..
        }) = item.map(|item| &item.kind)
        else {
            return Err(changed());
        };
        if rewind::loses_context(context) {
            return Err(rewind::LOST_CONTEXT.to_owned());
        }
        if !self.files_ready() {
            return Err(rewind::PREPARING.to_owned());
        }
        let attachments = rewind::carried(attachments)?;
        let kept = self.pictures().len() + self.files().len();
        if kept + attachments.len() > MOST_PICTURES {
            return Err(rewind::NO_ROOM.to_owned());
        }
        Ok(Pending {
            turn: confirm.turn,
            restore_files,
            message: Message {
                text: text.clone(),
                got: vec![None; attachments.len()],
                attachments,
            },
            sent: None,
        })
    }

    fn get_carried(&mut self, thread: String, index: usize, carried: Carried) {
        let ask = Call::read("assets.createUrl", rewind::resource(&carried));
        self.call(ask, move |main, answer| {
            let address = answer.ok();
            let address = address.as_ref().and_then(attached::address);
            let Some(path) = address.map(str::to_owned) else {
                main.without_carried(&thread, &carried);
                return;
            };
            main.get_file(
                Source::Path(path),
                |_| None,
                move |main, file| {
                    match file {
                        Ok(file) => main.got_carried(&thread, index, &carried, file.bytes),
                        Err(_) => main.without_carried(&thread, &carried),
                    };
                },
            );
        });
    }

    /// Nothing has been thrown away yet, and nothing will be.
    fn without_carried(&mut self, thread: &str, carried: &Carried) {
        if self.rewind.pending.remove(thread).is_some() {
            let why = format!("Could not restore attachment: {}", carried.name);
            self.rewind_failed(thread, why);
            self.refold();
        }
    }

    fn got_carried(&mut self, thread: &str, index: usize, carried: &Carried, bytes: Arc<[u8]>) {
        if carried.picture && Picture::new(&carried.name, bytes.to_vec()).is_none() {
            self.without_carried(thread, carried);
            return;
        }
        let Some(pending) = self.rewind.pending.get_mut(thread) else {
            return;
        };
        if pending.sent.is_some() {
            return;
        }
        if let Some(got) = pending.message.got.get_mut(index) {
            *got = Some(bytes);
        }
        if pending.message.got.iter().all(Option::is_some) {
            self.dispatch_rewind(thread);
        }
    }

    /// Asks the server to throw the turns away.
    fn dispatch_rewind(&mut self, thread: &str) {
        let Some(pending) = self.rewind.pending.get(thread) else {
            return;
        };
        let (turn, restore_files) = (pending.turn, pending.restore_files);
        let request = self.new_id("command");
        // What is asked for has to fit the thread as it is now.
        let open = self.thread().filter(|open| open.id == thread);
        let ready = open.and_then(|open| {
            let watch = rewind::watch(&open.rewind, &request, turn)?;
            let mark = rewind::mark_for(&open.rewind, turn)?;
            let command = rewind::command(thread, &request, mark, restore_files);
            Some((watch, command))
        });
        let refusal = match ready {
            Some(_) => self.rewind_refusal(self.turn_runs()),
            None => Some(rewind::CHANGED.to_owned()),
        };
        if let Some(why) = refusal {
            self.rewind.pending.remove(thread);
            self.rewind_failed(thread, why);
            self.refold();
            return;
        }
        let Some((watch, command)) = ready else { return };
        if let Some(pending) = self.rewind.pending.get_mut(thread) {
            pending.sent = Some(Sent {
                watch,
                accepted: false,
                deadline: None,
                given_up: false,
            });
        }
        let thread = thread.to_owned();
        self.call(Call::command(command), move |main, answer| {
            main.rewind_answered(&thread, &request, answer);
        });
    }

    fn rewind_answered(&mut self, thread: &str, request: &str, answer: Result<Value, Refusal>) {
        let Some(pending) = self.rewind.pending.get_mut(thread) else {
            return;
        };
        let Some(sent) = &mut pending.sent else {
            return;
        };
        if sent.watch.request != request {
            return;
        }
        match answer {
            Ok(_) => sent.accepted = true,
            // It may have been done: the message is kept for that.
            Err(refusal) if refusal.tag == NOT_REACHED => {
                sent.accepted = true;
                sent.given_up = true;
                self.rewind_failed(thread, refusal.text);
            }
            Err(refusal) => {
                self.rewind.pending.remove(thread);
                self.rewind_failed(thread, refusal.text);
            }
        }
        self.follow_rewind();
        self.refold();
    }

    /// Looks whether the open thread has gone back, after each change of it.
    pub(super) fn follow_rewind(&mut self) {
        let Some(id) = self.thread().map(|thread| thread.id.clone()) else {
            return;
        };
        if let Some(why) = self.rewind.errors.remove(&id) {
            self.notice = Some(why);
        }
        let outcome = self.thread().and_then(|thread| {
            let sent = self.rewind.pending.get(&id)?.sent.as_ref()?;
            Some(rewind::outcome(&thread.rewind, &sent.watch, sent.accepted))
        });
        match outcome {
            None | Some(Outcome::Waiting) => {}
            Some(Outcome::Failed(why)) => {
                self.rewind.pending.remove(&id);
                self.notice = Some(why);
            }
            Some(Outcome::Done(unrestored)) => {
                if let Some(pending) = self.rewind.pending.remove(&id) {
                    self.give_message_back(&id, pending.message);
                }
                if let Some(warning) = rewind::unrestored_warning(&unrestored) {
                    self.notice = Some(warning);
                }
                self.rewind.focus = true;
            }
        }
    }

    fn give_message_back(&mut self, thread: &str, message: Message) {
        let restored = rewind::restored_prompt(&message.text);
        if !restored.is_empty() {
            let open = self.thread_id() == Some(thread);
            match &mut self.asking {
                // The field answers a question: the message waits with what was written before.
                Some(asking) if open => asking.kept = rewind::joined(&asking.kept, &restored),
                _ if open => {
                    let text = rewind::joined(&self.draft.text, &restored);
                    self.draft.replace_text(text);
                }
                _ => {
                    let draft = self.drafts.entry(thread.to_owned()).or_default();
                    *draft = rewind::joined(draft, &restored);
                }
            }
        }
        let mut pictures = Vec::new();
        for (attachment, bytes) in message.attachments.iter().zip(message.got) {
            let Some(bytes) = bytes else { continue };
            if !attachment.picture {
                self.restore_file(thread, &attachment.name, bytes.to_vec());
            } else if let Some(picture) = Picture::new(&attachment.name, bytes.to_vec()) {
                self.make_thumbnail(&picture);
                pictures.push(picture);
            }
        }
        self.field.give_back(thread, pictures);
    }

    /// Whether the field is to have the keys now; once.
    pub(super) fn take_rewind_focus(&mut self) -> bool {
        std::mem::take(&mut self.rewind.focus)
    }

    /// Gives up on a rewind that takes too long; answers when to look again.
    pub fn rewind_clock(&mut self, now: Millis) -> Option<Millis> {
        let mut late = Vec::new();
        let mut next: Option<Millis> = None;
        for (thread, pending) in &mut self.rewind.pending {
            let Some(sent) = &mut pending.sent else {
                continue;
            };
            if sent.given_up {
                continue;
            }
            let deadline = *sent.deadline.get_or_insert(now + rewind::PATIENCE_MS);
            if now >= deadline {
                sent.given_up = true;
                late.push(thread.clone());
            } else {
                next = Some(next.map_or(deadline, |next| next.min(deadline)));
            }
        }
        for thread in late {
            self.rewind_failed(&thread, rewind::TIMED_OUT.to_owned());
            self.refold();
        }
        next
    }
}
