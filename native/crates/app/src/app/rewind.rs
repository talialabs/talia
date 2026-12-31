//! Editing an earlier message and going back to it: the state, and what changes it. What decides is
//! in the client's `rewind`; here it is asked, carried out, and the message put back.
//!
//! The order matters: the message's text and attachments are in hand before the server is asked to
//! throw it away, and they go into the field only when the thread shows that it did. A try that the
//! app has given up on may still succeed, so it is kept until it fails or another does its work.

use std::collections::HashMap;
use std::sync::Arc;

use serde_json::{Value, json};
use talia_native_client::attached::{self, Source};
use talia_native_client::places::files::File;
use talia_native_client::rewind::{self, Carried, Conditions, Outcome, Restore, Watch};
use talia_native_client::send::{MOST_PICTURES, Picture};
use talia_native_client::thread::{Kind, RunStatus};
use talia_native_client::time::Millis;
use talia_native_client::{Call, NOT_REACHED, Refusal};

use super::{Connection, Main, attached_words};

/// The confirmation that is shown.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Confirm {
    pub thread: String,
    pub item: String,
    /// The turn that the thread goes back to.
    pub turn: u32,
    /// Of the thread's task folder, asked where the folder's own snapshot is missing.
    pub project_is_worktree: Option<bool>,
}

/// The message that is to come back.
struct Message {
    text: String,
    /// Comments on lines and excerpts of a terminal, which go back with the words.
    context: Vec<Value>,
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
    /// What the app said then, which is taken back if it was wrong.
    told: Option<String>,
}

struct Pending {
    /// Which try of the app this is: what arrives for another is not for this one.
    attempt: u64,
    turn: u32,
    restore_files: bool,
    message: Message,
    /// None while the attachments are got.
    sent: Option<Sent>,
}

/// The messages of this app that are going into a thread.
#[derive(Default)]
struct OnWay {
    /// Sends that the server has not answered.
    unanswered: u32,
    /// Where the answered ones are in the server's log: the thread shows them from there on.
    sequence: i64,
}

#[derive(Default)]
pub struct State {
    pub confirm: Option<Confirm>,
    /// By thread, the oldest first. All but the last have been given up.
    pending: HashMap<String, Vec<Pending>>,
    attempts: u64,
    on_way: HashMap<String, OnWay>,
    /// Failures of threads that were not open.
    errors: HashMap<String, String>,
    /// The field is to have the keys.
    focus: bool,
}

impl State {
    /// For the screen that takes the place of another over the same server: what was asked for and
    /// not yet shown comes along. No answer of the old connection arrives here.
    pub(super) fn take_over(&mut self, old: State) {
        self.attempts = old.attempts;
        self.errors = old.errors;
        // The closing connection still says what became of them.
        self.on_way = old.on_way;
        for (thread, mut tries) in old.pending {
            let before = tries.len();
            // One that still gets its attachments has thrown nothing away, and will not now.
            tries.retain(|one| one.sent.is_some());
            if tries.len() < before {
                self.errors
                    .insert(thread.clone(), rewind::CHANGED.to_owned());
            }
            for sent in tries.iter_mut().filter_map(|one| one.sent.as_mut()) {
                // Unanswered for good: the thread says whether it was done.
                if !sent.accepted && !sent.given_up {
                    sent.told = Some(rewind::NO_ANSWER.to_owned());
                    self.errors
                        .insert(thread.clone(), rewind::NO_ANSWER.to_owned());
                }
                sent.given_up |= !sent.accepted;
                sent.accepted = true;
            }
            if !tries.is_empty() {
                self.pending.insert(thread, tries);
            }
        }
    }
}

impl Main {
    /// Whether the open thread is being rewound: nothing is sent into it meanwhile.
    #[must_use]
    pub fn rewinding(&self) -> bool {
        self.thread_id().is_some_and(|id| self.is_rewinding(id))
    }

    pub(super) fn is_rewinding(&self, thread: &str) -> bool {
        let tries = self.rewind.pending.get(thread);
        tries.is_some_and(|tries| {
            let given_up = |one: &Pending| one.sent.as_ref().is_some_and(|sent| sent.given_up);
            !tries.iter().all(given_up)
        })
    }

    /// Draws the rows of a thread again where they are on the screen.
    fn refold_thread(&mut self, thread: &str) {
        if let Some(pane) = self.pane_of(thread) {
            self.in_pane(pane, Self::refold);
        }
    }

    pub(super) fn message_sent_off(&mut self, thread: &str) {
        let way = self.rewind.on_way.entry(thread.to_owned()).or_default();
        way.unanswered += 1;
        self.drop_limits_panel(thread);
        self.refold_thread(thread);
    }

    /// The server has answered: with its place in the log, or with none when it did not take it.
    pub(super) fn message_answered(&mut self, thread: &str, sequence: Option<i64>) {
        if let Some(way) = self.rewind.on_way.get_mut(thread) {
            way.unanswered = way.unanswered.saturating_sub(1);
            way.sequence = way.sequence.max(sequence.unwrap_or_default());
            self.refold_thread(thread);
        }
    }

    /// Whether a message is going into the open thread that it does not show yet. The server takes a
    /// rewind all the same, and the message would land in what is left.
    pub(super) fn message_on_its_way(&self) -> bool {
        let Some(id) = self.thread_id() else {
            return false;
        };
        self.rewind.on_way.get(id).is_some_and(|way| {
            let shown = self.thread().map(|thread| thread.rewind.sequence);
            way.unanswered > 0 || shown.is_none_or(|shown| shown < way.sequence)
        })
    }

    fn turn_runs(&self) -> bool {
        let listed = { self.thread_row() }.is_some_and(|row| self.is_listed_running(row));
        let running = self.thread().is_some_and(|thread| {
            let mut runs = thread.runs.iter();
            thread.rewind.starting || runs.any(|run| run.status == RunStatus::Running)
        });
        listed || running
    }

    /// Whether something is under way that no rewind may be begun beside.
    fn rewind_busy(&self) -> bool {
        self.turn_runs() || self.message_on_its_way() || self.rewinding()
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
        self.rewind_supported().then(|| self.rewind_busy())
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
        if let Some(pane) = self.pane_of(thread) {
            self.in_pane(pane, |main| main.notice = Some(why));
        } else {
            self.rewind.errors.insert(thread.to_owned(), why);
        }
    }

    /// "Edit from here" was pressed.
    pub fn ask_rewind(&mut self, item: &str) {
        let Some(thread) = self.thread_id().map(str::to_owned) else {
            return;
        };
        let Some(&turn) = self.thread().and_then(|open| open.rewind.targets.get(item)) else {
            return;
        };
        if let Some(why) = self.rewind_refusal(self.rewind_busy()) {
            self.notice = Some(why);
            return;
        }
        self.rewind.confirm = Some(Confirm {
            thread,
            item: item.to_owned(),
            turn,
            project_is_worktree: None,
        });
        self.ask_task_folder(item, turn);
    }

    /// Only a missing snapshot depends on the task folder: its repositories may still go back.
    fn ask_task_folder(&mut self, item: &str, turn: u32) {
        let missing = self.thread().is_some_and(|open| {
            rewind::mark_for(&open.rewind, turn).is_some_and(|mark| mark.status == "missing")
        });
        let folder = { self.thread_row() }
            .filter(|row| row.worktree && missing)
            .map(|row| row.cwd.clone());
        let Some(folder) = folder else { return };
        let item = item.to_owned();
        let ask = Call::read("workspace.taskFolder", json!({"worktreePath": folder}));
        self.call(ask, move |main, answer| {
            let confirm = main.rewind.confirm.as_mut();
            let Some(confirm) = confirm.filter(|confirm| confirm.item == item) else {
                return;
            };
            // Unanswered, the button stays off.
            confirm.project_is_worktree = answer
                .ok()
                .and_then(|answer| answer["taskFolder"]["projectIsWorktree"].as_bool());
        });
    }

    /// The confirmation of a thread on the screen, and what can go back besides the chat.
    #[must_use]
    pub fn rewind_question(&self) -> Option<Option<Restore>> {
        let confirm = self.rewind.confirm.as_ref()?;
        self.with_pane(self.pane_of(&confirm.thread)?, |main| {
            main.rewind_question_here(confirm)
        })?
    }

    fn rewind_question_here(&self, confirm: &Confirm) -> Option<Option<Restore>> {
        let open = self.thread()?;
        (confirm.thread == open.id).then(|| {
            let worktree = self.thread_row().is_some_and(|row| row.worktree);
            rewind::mark_for(&open.rewind, confirm.turn).and_then(|mark| {
                rewind::file_restore(&open.rewind, mark, worktree, confirm.project_is_worktree)
            })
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
        if restore_files && restores.is_none() {
            return;
        }
        let Some(confirm) = self.rewind.confirm.take() else {
            return;
        };
        if let Some(pane) = self.pane_of(&confirm.thread) {
            self.in_pane(pane, |main| main.rewind_confirmed(&confirm, restore_files));
        }
    }

    fn rewind_confirmed(&mut self, confirm: &Confirm, restore_files: bool) {
        let thread = confirm.thread.clone();
        self.renew_files();
        match self.rewind_of(confirm, restore_files) {
            Ok(mut pending) => {
                self.notice = None;
                self.rewind.attempts += 1;
                let attempt = self.rewind.attempts;
                pending.attempt = attempt;
                let attachments = pending.message.attachments.clone();
                let tries = self.rewind.pending.entry(thread.clone()).or_default();
                tries.push(pending);
                if attachments.is_empty() {
                    self.dispatch_rewind(&thread, attempt);
                }
                for (index, attachment) in attachments.into_iter().enumerate() {
                    self.get_carried(thread.clone(), attempt, index, attachment);
                }
            }
            Err(why) => self.notice = Some(why),
        }
        self.refold();
    }

    /// What a confirmed rewind starts with, or why it does not.
    fn rewind_of(&self, confirm: &Confirm, restore_files: bool) -> Result<Pending, String> {
        if let Some(why) = self.rewind_refusal(self.rewind_busy()) {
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
            attempt: 0,
            turn: confirm.turn,
            restore_files,
            message: Message {
                text: text.clone(),
                context: rewind::carried_context(context),
                got: vec![None; attachments.len()],
                attachments,
            },
            sent: None,
        })
    }

    fn attempt_mut(&mut self, thread: &str, attempt: u64) -> Option<&mut Pending> {
        let tries = self.rewind.pending.get_mut(thread)?;
        tries.iter_mut().find(|one| one.attempt == attempt)
    }

    fn drop_attempt(&mut self, thread: &str, attempt: u64) {
        if let Some(tries) = self.rewind.pending.get_mut(thread) {
            tries.retain(|one| one.attempt != attempt);
            if tries.is_empty() {
                self.rewind.pending.remove(thread);
            }
        }
    }

    fn get_carried(&mut self, thread: String, attempt: u64, index: usize, carried: Carried) {
        let ask = Call::read("assets.createUrl", rewind::resource(&carried));
        self.call(ask, move |main, answer| {
            let address = answer.ok();
            let address = address.as_ref().and_then(attached::address);
            let Some(path) = address.map(str::to_owned) else {
                main.without_carried(&thread, attempt, &carried);
                return;
            };
            main.get_file(
                Source::Path(path),
                |_| None,
                move |main, file| {
                    match file {
                        Ok(file) => {
                            main.got_carried(&thread, attempt, index, &carried, file.bytes);
                        }
                        Err(_) => main.without_carried(&thread, attempt, &carried),
                    };
                },
            );
        });
    }

    /// Nothing has been thrown away yet for this try, and nothing will be.
    fn without_carried(&mut self, thread: &str, attempt: u64, carried: &Carried) {
        let unsent = self.attempt_mut(thread, attempt);
        if unsent.is_some_and(|pending| pending.sent.is_none()) {
            self.drop_attempt(thread, attempt);
            let why = format!("Could not restore attachment: {}", carried.name);
            self.rewind_failed(thread, why);
            self.refold();
        }
    }

    fn got_carried(
        &mut self,
        thread: &str,
        attempt: u64,
        index: usize,
        carried: &Carried,
        bytes: Arc<[u8]>,
    ) {
        if carried.picture && Picture::new(&carried.name, bytes.to_vec()).is_none() {
            self.without_carried(thread, attempt, carried);
            return;
        }
        let Some(pending) = self.attempt_mut(thread, attempt) else {
            return;
        };
        if pending.sent.is_some() {
            return;
        }
        if let Some(got) = pending.message.got.get_mut(index) {
            *got = Some(bytes);
        }
        if pending.message.got.iter().all(Option::is_some) {
            self.dispatch_rewind(thread, attempt);
        }
    }

    /// Asks the server to throw the turns away.
    fn dispatch_rewind(&mut self, thread: &str, attempt: u64) {
        let Some(pending) = self.attempt_mut(thread, attempt) else {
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
            Some(_) => self.rewind_refusal(self.turn_runs() || self.message_on_its_way()),
            None => Some(rewind::CHANGED.to_owned()),
        };
        if let Some(why) = refusal {
            self.drop_attempt(thread, attempt);
            self.rewind_failed(thread, why);
            self.refold();
            return;
        }
        let Some((watch, command)) = ready else {
            return;
        };
        if let Some(pending) = self.attempt_mut(thread, attempt) {
            pending.sent = Some(Sent {
                watch,
                accepted: false,
                deadline: None,
                given_up: false,
                told: None,
            });
        }
        let thread = thread.to_owned();
        // Once only: sent again after a broken connection, it would throw away whatever has been
        // done since, such as a turn begun in another window.
        let once = Call::change("orchestration.dispatchCommand", command);
        self.call(once, move |main, answer| {
            main.rewind_answered(&thread, attempt, answer);
        });
    }

    fn rewind_answered(&mut self, thread: &str, attempt: u64, answer: Result<Value, Refusal>) {
        let pending = self.attempt_mut(thread, attempt);
        let Some(sent) = pending.and_then(|pending| pending.sent.as_mut()) else {
            return;
        };
        match answer {
            Ok(_) => sent.accepted = true,
            // It may have been done: the message is kept for that.
            Err(refusal) if refusal.tag == NOT_REACHED => {
                sent.accepted = true;
                sent.given_up = true;
                sent.told = Some(refusal.text.clone());
                self.rewind_failed(thread, refusal.text);
            }
            Err(refusal) => {
                self.drop_attempt(thread, attempt);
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
        let Some((open, tries)) = self.thread().zip(self.rewind.pending.get(&id)) else {
            return;
        };
        let outcomes: Vec<(u64, u32, Outcome)> = { tries.iter() }
            .filter_map(|one| {
                let sent = one.sent.as_ref()?;
                let outcome = rewind::outcome(&open.rewind, &sent.watch, sent.accepted);
                Some((one.attempt, one.turn, outcome))
            })
            .collect();
        let mut done: Option<(u32, Vec<String>)> = None;
        for (attempt, turn, outcome) in outcomes {
            match outcome {
                Outcome::Waiting => {}
                Outcome::Failed(why) => {
                    self.drop_attempt(&id, attempt);
                    self.notice = Some(why);
                }
                // The one that went back furthest; of two that went as far, the later.
                Outcome::Done(unrestored) => {
                    if done.as_ref().is_none_or(|(furthest, _)| turn <= *furthest) {
                        done = Some((turn, unrestored));
                    }
                }
            }
        }
        if let Some((turn, unrestored)) = done {
            let missing = self.gone_back(&id, turn);
            let lost = (!missing.is_empty())
                .then(|| format!("Could not restore attachment: {}", missing.join(", ")));
            let kept = rewind::unrestored_warning(&unrestored);
            let said: Vec<String> = lost.into_iter().chain(kept).collect();
            if !said.is_empty() {
                self.notice = Some(said.join(" "));
            }
            self.mark_line_comments();
            // Not out of the hands of somebody who types in another pane.
            self.rewind.focus = self.is_front();
        }
    }

    /// The thread has gone back to `turn`: every message that a try wanted from after it is gone,
    /// and comes back, once each. Answers with the attachments that do not.
    fn gone_back(&mut self, thread: &str, turn: u32) -> Vec<String> {
        let tries = self.rewind.pending.remove(thread).unwrap_or_default();
        let (mut gone, kept): (Vec<_>, Vec<_>) =
            tries.into_iter().partition(|one| one.turn >= turn);
        if !kept.is_empty() {
            self.rewind.pending.insert(thread.to_owned(), kept);
        }
        let told = |one: &Pending| one.sent.as_ref().and_then(|sent| sent.told.clone());
        if gone.iter().any(|one| {
            let told = told(one);
            told.is_some() && told == self.notice
        }) {
            self.notice = None;
        }
        // Of several tries for a message, the last one that was sent has all of it.
        gone.sort_by_key(|one| (one.turn, one.sent.is_none(), u64::MAX - one.attempt));
        gone.dedup_by_key(|one| one.turn);
        let mut missing = Vec::new();
        for one in gone {
            // A try that was still getting them has not got them all.
            let carried = one.message.attachments.iter().zip(&one.message.got);
            let lacking = carried.filter(|(_, got)| got.is_none());
            missing.extend(lacking.map(|(attachment, _)| attachment.name.clone()));
            self.give_message_back(thread, one.message);
        }
        missing
    }

    fn give_message_back(&mut self, thread: &str, message: Message) {
        let mut context = message.context;
        let (mut pictures, mut files) = (Vec::new(), Vec::new());
        for (attachment, bytes) in message.attachments.iter().zip(message.got) {
            let of_it = |record: &Value| {
                matches!(record["kind"].as_str(), Some("image" | "file"))
                    && record["attachmentId"] == *attachment.id
            };
            let Some(bytes) = bytes else {
                // Its chip would stand for nothing.
                context.retain(|record| !of_it(record));
                continue;
            };
            // The words name it by this.
            let record = context.iter().find(|record| of_it(record));
            let id = record.and_then(|record| record["contextId"].as_str());
            let kind = if attachment.picture {
                "image_"
            } else {
                "file_"
            };
            let id = id.map(|id| id.strip_prefix(kind).unwrap_or(id));
            if !attachment.picture {
                let mut file = File::new(0, &attachment.name, bytes.to_vec());
                id.unwrap_or_default().clone_into(&mut file.id);
                files.push(file);
            } else if let Some(mut picture) = Picture::new(&attachment.name, bytes.to_vec()) {
                id.unwrap_or_default().clone_into(&mut picture.id);
                pictures.push(self.name_picture(picture));
            }
        }
        // Before the words: their chips stand for these.
        attached_words::note_all(&pictures, &files);
        self.take_back_context(thread, &context);
        let restored = rewind::restored_prompt(&message.text, &context);
        if !restored.is_empty() {
            let open = self.thread_id() == Some(thread);
            if !open {
                let draft = self.drafts.entry(thread.to_owned()).or_default();
                *draft = rewind::joined(draft, &restored);
            } else if let Some(kept) = self.words_aside_mut() {
                // The field holds an answer or a queued message's words: it waits with the
                // thread's own.
                *kept = rewind::joined(kept, &restored);
            } else {
                // A quote in the message is a chip in the field again.
                let words = rewind::joined(&self.draft_words(), &restored);
                self.set_draft_words(&words);
            }
        }
        for picture in &pictures {
            self.make_thumbnail(picture);
        }
        self.field.give_back(thread, pictures);
        for tag in self.add_files(thread, files) {
            self.upload_file(thread.to_owned(), tag);
        }
    }

    /// The records of a rewound message go where those of a message being written are kept.
    fn take_back_context(&mut self, thread: &str, records: &[Value]) {
        let (comments, lines): (Vec<Value>, Vec<Value>) =
            { records.iter().cloned() }.partition(|record| record["kind"] == "review-comment");
        let comments = { comments.into_iter() }
            .filter_map(|record| serde_json::from_value(record).ok())
            .collect();
        self.restore_line_comments(thread, comments);
        // A picture's or a file's is made anew from what the message has.
        let lines = { lines.into_iter() }
            .filter(|record| !matches!(record["kind"].as_str(), Some("image" | "file")));
        self.keep_records(lines.collect());
    }

    /// Whether the field is to have the keys now; once.
    pub(super) fn take_rewind_focus(&mut self) -> bool {
        std::mem::take(&mut self.rewind.focus)
    }

    /// Gives up on a rewind that takes too long; answers when to look again.
    pub fn rewind_clock(&mut self, now: Millis) -> Option<Millis> {
        let mut late = Vec::new();
        let mut next: Option<Millis> = None;
        let tries = self.rewind.pending.iter_mut();
        for (thread, pending) in
            tries.flat_map(|(id, tries)| tries.iter_mut().map(move |it| (id, it)))
        {
            let Some(sent) = &mut pending.sent else {
                continue;
            };
            if sent.given_up {
                continue;
            }
            let deadline = *sent.deadline.get_or_insert(now + rewind::PATIENCE_MS);
            if now >= deadline {
                sent.given_up = true;
                sent.told = Some(rewind::TIMED_OUT.to_owned());
                late.push(thread.clone());
            } else {
                next = Some(next.map_or(deadline, |next| next.min(deadline)));
            }
        }
        for thread in late {
            self.rewind_failed(&thread, rewind::TIMED_OUT.to_owned());
            self.refold_thread(&thread);
        }
        next
    }
}
