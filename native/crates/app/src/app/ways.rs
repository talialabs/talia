//! The other ways a message leaves the field: once its files are up, with a step to another thread
//! after it, and aside, to be taken up in any thread.

use std::collections::HashSet;
use talia_native_client::turns::resume;

use rune::Tx;
use serde_json::{Value, json};
use talia_native_client::client::{Action, Follow, News};
use talia_native_client::connection::State as Connection;
use talia_native_client::places::files::Upload;
use talia_native_client::send::Outgoing;
use talia_native_client::send::{MOST_PICTURES, Picture};
use talia_native_client::time::Millis;
use talia_native_client::unsent::{Message, Unsent};
use talia_native_client::ways::{self, Files, MOST_STASHED};
use talia_native_client::wire::ModelSelection;
use talia_native_client::writing;

use super::notices::Notice;
use super::*;

/// Where a person goes when the message has left.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Then {
    /// To a new thread of the project. A new thread's own message starts it in background so.
    New,
    /// To the thread under this one in the list.
    Next,
}

#[derive(Default)]
pub struct State {
    /// Messages that wait for their files.
    held: Vec<Held>,
    /// New threads started in background, until the server answers.
    background: HashSet<String>,
    menu: Option<Menu>,
    /// Runs whose suggestion Escape put away.
    dismissed: HashSet<String>,
    /// The time of the last wake-up, for what is put aside.
    pub(super) now: Millis,
}

/// What is heard about one thread's next prompt. Each pane has its thread's.
pub(super) struct Suggestion {
    thread: String,
    /// Of the stream.
    number: u64,
    value: Option<(String, String)>,
}

/// The open list of what was put aside.
struct Menu {
    /// The entry the arrows stand on.
    at: usize,
    /// The thread and words it was opened over: it closes when they change.
    over: (Option<String>, String),
    /// The prompt whose deletion is asked about.
    deleting: Option<String>,
}

struct Held {
    thread: String,
    queue: bool,
    /// No turn was ahead when the person pressed, so that there was nothing to queue behind or to
    /// steer. Else it goes as it was sent: by the key and the setting of then.
    idle: bool,
    then: Option<Then>,
    /// What was to be sent. A change to it takes the send back.
    message: Written,
    /// It waits for the checkout that its new thread was opened for.
    checkout: bool,
    /// The last picture that was begun when the person pressed.
    pictures: u64,
    /// The field offered a compaction when Send was pressed: what goes after the thread was left
    /// goes behind it all the same.
    compacts: bool,
    /// The model that the field showed last. What may take the place of an account that is gone is
    /// known only while the thread is open.
    model: Option<ModelSelection>,
}

#[derive(PartialEq)]
pub(super) struct Written {
    words: String,
    pictures: Vec<Picture>,
    /// The files' numbers: how far they are is not a change.
    files: Vec<u64>,
    /// The answer it replies to.
    reply: Option<Value>,
}

impl Main {
    pub(crate) fn note_ways_time(&mut self, now: Millis) {
        self.ways.now = now;
    }

    /// What would be sent for a thread now.
    pub(super) fn written_for(&self, thread: &str) -> Written {
        let words = if self.thread_id() == Some(thread) {
            self.draft_words()
        } else {
            self.drafts.get(thread).cloned().unwrap_or_default()
        };
        let files = self.attached_files().get(thread);
        Written {
            words,
            pictures: self.field.pictures.get(thread).cloned().unwrap_or_default(),
            files: files.into_iter().flatten().map(|file| file.tag).collect(),
            reply: self.field.replies.get(thread).cloned(),
        }
    }

    pub(crate) fn hold(&mut self, thread: &str, queue: bool, then: Option<Then>) {
        let held = Held {
            thread: thread.to_owned(),
            queue,
            idle: self.thread_id() == Some(thread) && !self.turn_is_ahead(),
            then,
            message: self.written_for(thread),
            checkout: self.checkout_runs(thread),
            pictures: self.pictures_begun(),
            compacts: self.compaction_offer().is_some_and(|offer| !offer.keep),
            model: self.shown_for(thread),
        };
        self.cancel_held(thread);
        self.ways.held.push(held);
    }

    fn shown_for(&self, thread: &str) -> Option<ModelSelection> {
        let row = self.view.shell.thread(thread)?;
        Some(self.sent_selection(row))
    }

    /// A picture that was being made ready is part of the message that waits for it.
    pub(super) fn held_gets(&mut self, thread: &str, picture: &Picture) {
        for held in &mut self.ways.held {
            if held.thread == thread {
                held.message.pictures.push(picture.clone());
            }
        }
    }

    /// The app has put a chip into the words of a message, or taken one out: one that waits with
    /// these words goes with the change.
    pub(super) fn held_says(&mut self, thread: &str, before: &str, after: &str) {
        let held = self.ways.held.iter_mut();
        for held in held.filter(|held| held.thread == thread && held.message.words == before) {
            after.clone_into(&mut held.message.words);
        }
    }

    /// Whether a message of the thread waits that was sent off before this picture was begun.
    pub(super) fn added_since_sent(&self, thread: &str, picture: u64) -> bool {
        let mut held = self.ways.held.iter();
        held.any(|held| held.thread == thread && picture > held.pictures)
    }

    /// Takes a message that waits back, and says why. Nothing when none waits.
    pub(super) fn take_back_held(&mut self, thread: &str, why: &str) {
        if self.ways.held.iter().any(|held| held.thread == thread) {
            self.cancel_held(thread);
            self.notify(Notice::warning("Message not sent").text(why.to_owned()));
        }
    }

    /// The same for a file that was not there yet when the message was sent off.
    pub(super) fn held_gets_file(&mut self, thread: &str, tag: u64) {
        for held in &mut self.ways.held {
            if held.thread == thread {
                held.message.files.push(tag);
            }
        }
    }

    /// Something of the thread's message is not in it yet: a picture that is made ready, or
    /// another server's thread that is being read.
    #[must_use]
    pub fn is_awaited(&self, thread: &str) -> bool {
        self.pictures_coming(thread) + self.files_coming(thread) > 0
    }

    pub(super) fn cancel_held(&mut self, thread: &str) {
        self.ways.held.retain(|held| held.thread != thread);
    }

    pub(super) fn holds_send_of(&self, thread: &str) -> bool {
        self.ways.held.iter().any(|held| held.thread == thread)
    }

    /// The checkout is there: what waited for it goes on, if its new thread is still shown. One
    /// that the person left keeps its words.
    pub(super) fn release_held(&mut self, thread: &str) {
        if self.pane_of(thread).is_none() {
            self.cancel_held(thread);
            return;
        }
        for held in &mut self.ways.held {
            if held.thread == thread {
                held.checkout = false;
            }
        }
    }

    /// The message of the open thread waits for its files, or for its checkout.
    #[must_use]
    pub fn sending_is_held(&self) -> bool {
        let open = self.thread_id();
        open.is_some_and(|open| self.ways.held.iter().any(|held| held.thread == open))
    }

    /// "Cancel": the message stays in the field.
    pub fn cancel_held_send(&mut self) {
        if let Some(thread) = self.thread_id().map(str::to_owned) {
            self.cancel_held(&thread);
        }
    }

    /// Sends what waited and can go now, and drops what was changed since. True when something
    /// happened.
    pub(crate) fn send_held(&mut self, tx: &mut Tx) -> bool {
        self.close_outdated_stash();
        if self.ways.held.is_empty() {
            return false;
        }
        let mut happened = false;
        for held in std::mem::take(&mut self.ways.held) {
            // Its field is that of the pane which shows it, wherever the keyboard is.
            happened |= match self.pane_of(&held.thread) {
                Some(pane) => self.in_pane(pane, |main| main.look_at_held(held, true, tx)),
                None => Some(self.look_at_held(held, false, tx)),
            }
            .unwrap_or_default();
        }
        happened
    }

    /// One message that waits, in the pane that shows its thread if one has it `open`.
    fn look_at_held(&mut self, mut held: Held, open: bool, tx: &mut Tx) -> bool {
        let thread = held.thread.clone();
        if open {
            held.model = self.shown_for(&thread);
        }
        let busy = open && self.editing_queued().is_some();
        if busy || self.is_rewinding(&thread) || self.written_for(&thread) != held.message {
            return true;
        }
        if held.checkout {
            if self.checkout_runs(&thread) {
                self.ways.held.push(held);
                return false;
            }
            // The person put the checkout away.
            return true;
        }
        // Behind a message that is not with the server yet. That one's own end tells what becomes
        // of this one, so a lost connection does not drop it.
        if self.would_overtake(&thread) {
            self.ways.held.push(held);
            return false;
        }
        if !matches!(self.view.connection, Connection::Connected { .. }) {
            if open {
                self.notice = Some("Not sent. Not connected.".into());
            }
            return true;
        }
        if self.has_keys(&thread) {
            let why = "Secure or remove pending keys before sending.";
            self.notify(Notice::error("Message not sent").text(why));
            return true;
        }
        let attached = self.attached_files().get(&thread);
        let state = match ways::files(attached.map_or(&[], Vec::as_slice)) {
            Files::Up if self.is_awaited(&thread) => Files::Going,
            state => state,
        };
        match state {
            Files::Going => {
                self.ways.held.push(held);
                return false;
            }
            Files::Failed(name) => {
                let why = format!("{name} could not be uploaded.");
                self.notify(Notice::error("Message not sent").text(why));
            }
            Files::Up if open => {
                let queue = if held.idle {
                    self.follow_up_queues(false)
                } else {
                    held.queue
                };
                self.send_then(tx, queue, held.then);
            }
            // Its first message makes a worktree, which is done from the thread only.
            Files::Up
                if { self.view.shell.thread(&thread) }
                    .is_some_and(|row| self.waits_for_worktree(row)) =>
            {
                self.notify(
                    Notice::warning("Not sent")
                        .text("You left the thread before its files were uploaded.")
                        .action("Open thread", move |main| main.open_thread(&thread))
                        .action_goes(),
                );
            }
            Files::Up if self.view.shell.thread(&thread).is_some() => {
                self.send_left(held);
            }
            // A new thread is started from its own page only.
            Files::Up => {
                self.notify(
                    Notice::warning("Not sent")
                        .text("You left the new thread before its files were uploaded.")
                        .action("Open draft", move |main| main.open_draft(&thread))
                        .action_goes(),
                );
            }
        }
        true
    }

    /// Sends what was written for a thread that is not open.
    fn send_left(&mut self, held: Held) {
        let (thread, compacts) = (held.thread.as_str(), held.compacts);
        let Some(row) = self.view.shell.thread(thread).cloned() else {
            return;
        };
        let follows = self.goes_into_turn(thread);
        let queue = if self.takes_none_yet(thread) {
            true
        } else if held.idle {
            let ahead = self.turn_begins(thread) || row.is_running();
            let asks = row.state == ThreadState::NeedsApproval;
            talia_native_client::preferences::queues(self.device(), ahead, asks, false)
        } else {
            held.queue
        };
        let text = self.drafts.remove(thread).unwrap_or_default();
        let (model, access) = self.take_changes_left(&row, held.model);
        let text = writing::as_sent(&text).trim().to_owned();
        let typed = text.clone();
        // It was pending when Send was pressed: it goes with this message, not the next one.
        let text = self.take_reply(thread, text);
        let message = Outgoing {
            id: self.new_id("command"),
            context: self.with_thread_context(self.message_context(thread, &text), &text),
            leave_plan: row.plan_mode,
            text,
            queue,
            follows,
            pictures: self.field.take(thread),
            files: self.take_files(thread),
            model,
            access,
            compact_first: compacts && resume::compacts_first(false, &typed),
            fresh: self.fresh.remove(thread),
            done: Vec::new(),
        };
        self.doubts.remove(thread);
        self.forget_gone_draft(thread);
        self.came_back.remove(thread);
        self.message_sent_off(thread);
        self.sending(thread, &message);
        self.show_sent(thread, &message);
        let thread = thread.to_owned();
        self.act(Action::Send { thread, message });
    }

    /// Where `then` leads from the open thread, read before the send moves it in the list: a
    /// project, and the thread to open there if not a new one.
    pub(super) fn step_after(&self, then: Option<Then>) -> Option<(String, Option<String>)> {
        let then = then?;
        let row = self.thread_row()?;
        let next = match then {
            Then::New => None,
            Then::Next => ways::under(&self.listed_order(), &row.id).map(str::to_owned),
        };
        Some((row.project_id.clone(), next))
    }

    pub(super) fn take_step(&mut self, step: Option<(String, Option<String>)>) {
        match step {
            Some((_, Some(thread))) => self.open_thread(&thread),
            Some((project, None)) => self.new_thread_in(&project),
            None => {}
        }
    }

    pub(super) fn started_in_background(&mut self, thread: &str) {
        self.ways.background.insert(thread.to_owned());
    }

    /// Says that a thread started in background is there.
    pub(super) fn background_launched(&mut self, thread: &str) {
        if self.ways.background.remove(thread) && self.pane_of(thread).is_none() {
            let thread = thread.to_owned();
            self.notify(
                Notice::success("Started in background")
                    .action("Open", move |main| main.open_thread(&thread))
                    .action_goes(),
            );
        }
    }

    /// Says that it is not, or not known to be when it `may_run`, unless its page is open: then the
    /// field says why. False when it was not started in background.
    pub(super) fn background_refused(&mut self, thread: &str, reason: &str, may_run: bool) -> bool {
        if !self.ways.background.remove(thread) || self.pane_of(thread).is_some() {
            return false;
        }
        let thread = thread.to_owned();
        let notice = if may_run {
            Notice::warning("Background task may not have started")
        } else {
            Notice::error("Background task failed")
        };
        self.notify(
            notice
                .text(reason)
                .action("Open draft", move |main| main.open_draft(&thread))
                .action_goes(),
        );
        true
    }

    /// Listens for the suggested prompt of the pane's thread, where the settings have it on and a run can
    /// have left one. True when what is listened to changed.
    pub(crate) fn follow_suggestion(&mut self) -> bool {
        let enabled = self.server_config().settings()["promptSuggestionsEnabled"] == true;
        let thread = self.thread().filter(|one| enabled && !one.runs.is_empty());
        let wanted = thread.map(|one| one.id.clone());
        let followed = self.suggestion.as_ref().map(|one| &one.thread);
        if followed == wanted.as_ref() {
            return false;
        }
        if let Some(old) = self.suggestion.take() {
            self.unfollow(old.number);
        }
        if let Some(thread) = wanted {
            let payload = json!({ "threadId": thread });
            let follow = Follow::always("orchestration.subscribePromptSuggestion", payload);
            let of = thread.clone();
            let number = self.follow(follow, move |main, news| main.heard_suggestion(&of, news));
            self.suggestion = Some(Suggestion {
                thread,
                number,
                value: None,
            });
        }
        true
    }

    /// A suggestion as a server would have sent it, for scenes.
    pub(crate) fn show_suggestion(&mut self, words: &str) {
        let thread = self.thread().and_then(|one| {
            let run = one.runs.last()?.id.clone();
            Some((one.id.clone(), run))
        });
        self.suggestion = thread.map(|(thread, run)| Suggestion {
            thread,
            number: 0,
            value: Some((run, words.to_owned())),
        });
    }

    fn heard_suggestion(&mut self, thread: &str, news: News) {
        let followed = self.suggestion.as_mut();
        let Some(followed) = followed.filter(|one| one.thread == thread) else {
            return;
        };
        match news {
            News::Values(values) => {
                if let Some(last) = values.last() {
                    followed.value = ways::suggested(last);
                }
            }
            News::Again | News::Ended(_) => followed.value = None,
        }
    }

    /// The next prompt the field offers: only where it would say nothing else.
    #[must_use]
    pub fn prompt_suggestion(&self) -> Option<&str> {
        let followed = self.suggestion.as_ref()?;
        let value = followed.value.as_ref()?;
        let thread = self.thread().filter(|one| one.id == followed.thread)?;
        let free = !self.ways.dismissed.contains(&value.0)
            && !self.fresh_armed()
            && !self.dictation_under_way()
            && self.waiting_queue(None).is_empty()
            && self.draft.text.is_empty()
            && self.pictures().is_empty()
            && self.files().is_empty()
            && self.question().is_none()
            && self.editing_queued().is_none()
            && self.new_draft().is_none()
            && self.approvals().next().is_none()
            && !self.is_running();
        ways::offered(value, &thread.runs).filter(|_| free)
    }

    /// Tab: the suggested prompt is written. False when none is offered.
    pub fn accept_suggestion(&mut self) -> bool {
        let Some(words) = self.prompt_suggestion().map(str::to_owned) else {
            return false;
        };
        self.set_draft_words(&words);
        true
    }

    /// Escape: that run's suggestion is offered no more.
    pub fn dismiss_suggestion(&mut self) -> bool {
        if self.prompt_suggestion().is_none() {
            return false;
        }
        let value = self.suggestion.as_ref().and_then(|one| one.value.as_ref());
        if let Some((run, _)) = value {
            self.ways.dismissed.insert(run.clone());
        }
        true
    }

    /// What was put aside, the newest first.
    #[must_use]
    pub fn stashed(&self) -> &[Unsent] {
        self.unsent.stashed()
    }

    /// The entry the arrows stand on, while the list is open.
    #[must_use]
    pub fn stash_menu(&self) -> Option<usize> {
        let at = self.ways.menu.as_ref()?.at;
        Some(at.min(self.stashed().len().saturating_sub(1)))
    }

    pub fn toggle_stash_menu(&mut self) {
        self.ways.menu = match self.ways.menu {
            Some(_) => None,
            None => Some(Menu {
                at: 0,
                over: (self.thread_id().map(str::to_owned), self.draft_words()),
                deleting: None,
            }),
        };
    }

    pub fn close_stash_menu(&mut self) {
        self.ways.menu = None;
    }

    pub fn move_in_stash(&mut self, up: bool) {
        let count = self.stashed().len();
        let Some(at) = self.stash_menu().filter(|_| count > 0) else {
            return;
        };
        let at = (at + if up { count - 1 } else { 1 }) % count;
        if let Some(menu) = &mut self.ways.menu {
            menu.at = at;
        }
    }

    fn close_outdated_stash(&mut self) {
        let Some(menu) = &self.ways.menu else {
            return;
        };
        if menu.over.0.as_deref() != self.thread_id() || menu.over.1 != self.draft_words() {
            self.ways.menu = None;
        }
    }

    /// ⌘S: puts what is written aside. With nothing written, takes up the one prompt that was put
    /// aside, or shows them. False where there is no message field to do it with.
    pub fn stash_key(&mut self) -> bool {
        let Some(thread) = self.thread_id().map(str::to_owned) else {
            return false;
        };
        // The field then holds a queued message's words.
        if self.editing_queued().is_some() {
            return false;
        }
        let text = self.draft_words();
        if text.trim().is_empty()
            && self.pending_reply().is_none()
            && self.pictures().is_empty()
            && self.files().is_empty()
            && !self.is_awaited(&thread)
        {
            match self.stashed() {
                [only] => {
                    let id = only.thread.clone();
                    self.unstash(&id);
                }
                _ => self.toggle_stash_menu(),
            }
            return true;
        }
        // A prompt is not put aside without its key.
        if self.has_keys(&thread) {
            let why = "Secure or remove pending keys before stashing.";
            self.notify(Notice::error(why));
            return true;
        }
        let state = match ways::files(self.files()) {
            Files::Up if self.is_awaited(&thread) => Files::Going,
            state => state,
        };
        match state {
            Files::Up => {}
            Files::Going => {
                self.notify(Notice::error(
                    "Wait for file uploads before stashing this prompt",
                ));
                return true;
            }
            Files::Failed(_) => {
                self.notify(Notice::error(
                    "Retry or remove failed file uploads before stashing this prompt",
                ));
                return true;
            }
        }
        if self.stashed().len() >= MOST_STASHED {
            let why = format!(
                "The stash holds {MOST_STASHED} prompts. Restore or delete one to make room; the \
                 composer was left as-is."
            );
            self.notify(Notice::error("Stash is full").text(why));
            return true;
        }
        // The comments on a diff that the words link to go along, to whichever thread takes them.
        let comments = self.linked_line_comments(&thread, &[&text]);
        let records = self.context_records(&text);
        let entry = Unsent {
            comments,
            records,
            reply: self.field.replies.remove(&thread),
            thread: self.new_id("stash"),
            written: Message {
                text,
                pictures: self.field.take(&thread),
                files: self.take_files(&thread),
            },
            stashed: Some(self.ways.now),
            ..Unsent::default()
        };
        self.unsent.put_aside(entry);
        self.cancel_held(&thread);
        self.leave_quotes();
        // Another `TextEdit` would lose the keyboard's focus.
        self.draft.replace_text("");
        self.notice = None;
        self.ways.menu = None;
        true
    }

    /// Puts a stashed prompt into the open thread's field, after what is there.
    pub fn unstash(&mut self, id: &str) {
        let Some(thread) = self.thread_id().map(str::to_owned) else {
            return;
        };
        if self.editing_queued().is_some() {
            self.notify(Notice::error(
                "Restore this prompt after the queued message is updated.",
            ));
            return;
        }
        let Some(entry) = self.stashed().iter().find(|one| one.thread == id) else {
            return;
        };
        let more = entry.written.pictures.len() + entry.written.files.len();
        if self.pictures().len() + self.files().len() + more > MOST_PICTURES {
            let why = format!("The composer is at its {MOST_PICTURES}-attachment limit.");
            self.notify(Notice::error("Could not restore this prompt").text(why));
            return;
        }
        let Some(entry) = self.unsent.take_aside(id) else {
            return;
        };
        let Message {
            text,
            pictures,
            mut files,
        } = entry.written;
        if !text.is_empty() {
            let now = self.draft_words();
            let words = match now.trim() {
                "" => text,
                _ => format!("{}\n\n{text}", now.trim_end()),
            };
            self.set_draft_words(&words);
        }
        self.restore_line_comments(&thread, entry.comments);
        self.mark_line_comments();
        self.keep_records(entry.records);
        // Only in the thread of the answer it replies to, and a pending one stays
        // (`useComposerStash`): no other thread has that answer.
        let here = |reply: &Value| {
            let of = &reply["citation"];
            of["threadId"] == thread.as_str()
                && of["environmentId"] == self.quotes.environment.as_str()
        };
        if let Some(reply) = entry.reply.filter(here) {
            self.field.replies.entry(thread.clone()).or_insert(reply);
        }
        for picture in &pictures {
            self.make_thumbnail(picture);
        }
        let kept = self.field.pictures.entry(thread.clone()).or_default();
        kept.extend(pictures);
        // The server may have thrown an earlier upload away by now: it is asked, and the file
        // is sent again only if so.
        let held: Vec<Option<String>> = files
            .iter_mut()
            .map(
                |file| match std::mem::replace(&mut file.upload, Upload::UnderWay) {
                    Upload::Done(id) => Some(id),
                    _ => None,
                },
            )
            .collect();
        for (tag, held) in self.add_files(&thread, files).into_iter().zip(held) {
            match held {
                Some(id) => self.verify_upload(thread.clone(), tag, id),
                None => self.upload_file(thread.clone(), tag),
            }
        }
        self.ways.menu = None;
    }

    /// Asks before a prompt goes that is kept nowhere else; none takes the question back.
    pub fn ask_delete_stashed(&mut self, id: Option<&str>) {
        if let Some(menu) = &mut self.ways.menu {
            menu.deleting = id.map(str::to_owned);
        }
    }

    /// The prompt that is asked about, while its list is open.
    #[must_use]
    pub fn stashed_deleting(&self) -> Option<&Unsent> {
        let id = self.ways.menu.as_ref()?.deleting.as_ref()?;
        self.stashed().iter().find(|one| one.thread == *id)
    }

    /// The question was agreed to.
    pub fn delete_stashed(&mut self, id: &str) {
        self.ask_delete_stashed(None);
        if let Some(gone) = self.unsent.take_aside(id) {
            self.release_uploads(&gone.written.files);
        }
        if self.stashed().is_empty() {
            self.ways.menu = None;
        }
    }
}
