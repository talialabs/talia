//! Sharing a thread with a guest: the dialog that makes the link, the end of a share, and the
//! answers to a guest's messages.
//!
//! The link lets in whoever has it. It is kept in the open dialog alone and goes with it: no
//! notice, no error and no name of an element has it.

use std::collections::{HashMap, HashSet};

use rune::WakeKey;
use talia_native_client::Call;
use talia_native_client::access::Secret;
use talia_native_client::connection::State as Connection;
use talia_native_client::guest_share::{self, Share};
use talia_native_client::time::Millis;

use super::notices::Notice;
use super::{App, Main};

pub(super) const WAKE: WakeKey = WakeKey::new(296);

/// How long the button says "Copied".
const COPIED_FOR: Millis = 2_000;

/// How long after a question about this session's rights that had no answer it is asked again.
const ASK_AGAIN: Millis = 5_000;

/// What stands around each message that waits: the guest's name, the buttons, and the room to the
/// next one.
const AROUND: f32 = 72.0;

/// What stands below the messages while the thread's folder is gone, among their heights.
pub(crate) const MISSING: &str = "missing-folder";

#[derive(Default)]
pub struct State {
    dialog: Option<Dialog>,
    /// Numbers the dialogs, so that no late answer finds a later one.
    last: u64,
    /// The shares that are being ended and the messages that are being answered, by their ids. One
    /// the server took stays here: its news may come after its answer.
    busy: HashSet<String>,
    /// How tall the messages that wait are, and what stands below them, by their pane and id.
    heights: HashMap<String, f32>,
    /// When to ask again what this session may do.
    ask_at: Option<Millis>,
    /// The time of the last look.
    now: Millis,
}

/// "Share with guest" while it is open.
pub struct Dialog {
    pub thread: String,
    number: u64,
    pub step: Step,
    copied: Option<Millis>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Step {
    Asking,
    Creating,
    Created(Secret),
    Failed(String),
}

impl Dialog {
    #[must_use]
    pub fn copied(&self) -> bool {
        self.copied.is_some()
    }
}

impl App {
    /// "Copy" was pressed in the dialog of this server.
    pub(crate) fn note_guest_link_copied(&mut self, server: &str, done: bool) {
        let now = (self.clock)();
        self.now = now;
        let Some(main) = self.server_mut(server) else {
            return;
        };
        if done {
            if let Some(dialog) = &mut main.guest_share.dialog {
                dialog.copied = Some(now + COPIED_FOR);
            }
        } else {
            let notice = Notice::error("Could not copy guest link");
            main.notify(notice.text("The system refused the clipboard."));
        }
    }
}

impl Main {
    fn hears_guests(&self) -> bool {
        matches!(self.view.connection, Connection::Connected { .. })
    }

    /// This session may make a guest's link on this server, and the server has them turned on.
    #[must_use]
    pub fn may_share_with_guests(&self) -> bool {
        guest_share::offered(self.server_config().value(), self.known_session())
    }

    /// The dialog can make a link now.
    #[must_use]
    pub fn can_make_guest_link(&self) -> bool {
        self.may_share_with_guests() && self.hears_guests() && !self.is_at_the_port_at_home()
    }

    /// The switch in Labs is off: no guest is let in.
    #[must_use]
    pub fn guest_links_paused(&self) -> bool {
        guest_share::paused(self.server_config().value())
    }

    /// Messages of a guest wait in this thread: until they are answered the server makes no new
    /// link. The list tells it of a thread that no pane shows.
    #[must_use]
    pub fn guest_messages_wait(&self, thread: &str) -> bool {
        if let Some(share) = self.guest_share_of(thread) {
            return share.is_some_and(|share| !share.waiting.is_empty());
        }
        let row = self.listed(thread);
        row.is_some_and(|row| row.facts.guests() > 0)
    }

    /// A share can be ended and a message answered now. For a session that may not, there are no
    /// buttons at all.
    #[must_use]
    pub fn can_answer_guests(&self) -> bool {
        self.may_operate() && self.hears_guests()
    }

    pub fn open_guest_share(&mut self, thread: &str) {
        if self.listed(thread).is_none() || !self.may_share_with_guests() {
            return;
        }
        self.guest_share.last += 1;
        self.guest_share.dialog = Some(Dialog {
            thread: thread.to_owned(),
            number: self.guest_share.last,
            step: Step::Asking,
            copied: None,
        });
    }

    #[must_use]
    pub fn guest_dialog(&self) -> Option<&Dialog> {
        self.guest_share.dialog.as_ref()
    }

    /// "Done", "Cancel", Escape and a press beside it. Not while the link is being made: nobody
    /// would see it then, and the server says it only once.
    pub fn close_guest_share(&mut self) {
        let dialog = self.guest_share.dialog.as_ref();
        if dialog.is_some_and(|dialog| dialog.step != Step::Creating) {
            self.guest_share.dialog = None;
        }
    }

    /// What is known of the share of a thread: nothing of one that no pane shows.
    #[must_use]
    pub fn guest_share_of(&self, thread: &str) -> Option<Option<Share>> {
        let shown = self.of_panes(|main| {
            let view = main
                .thread()
                .filter(|view| view.loaded && view.id == thread);
            view.map(|view| view.shared.clone())
        });
        shown.into_iter().flatten().next()
    }

    pub fn create_guest_link(&mut self) {
        let waits = { self.guest_share.dialog.as_ref() }
            .is_some_and(|dialog| self.guest_messages_wait(&dialog.thread));
        if waits || !self.can_make_guest_link() {
            return;
        }
        let Some(dialog) = &mut self.guest_share.dialog else {
            return;
        };
        if !matches!(dialog.step, Step::Asking | Step::Failed(_)) {
            return;
        }
        dialog.step = Step::Creating;
        let number = dialog.number;
        let call = guest_share::create(&dialog.thread);
        self.call(call, move |main, answer| {
            let step = match answer {
                Ok(answer) => guest_share::link(&answer).map(Step::Created),
                Err(refusal) if refusal.text.is_empty() => None,
                Err(refusal) => Some(Step::Failed(refusal.text)),
            };
            let dialog = main.guest_share.dialog.as_mut();
            if let Some(dialog) = dialog.filter(|dialog| dialog.number == number) {
                let failed = || Step::Failed("Could not create a guest link.".to_owned());
                dialog.step = step.unwrap_or_else(failed);
            }
        });
    }

    /// The share, or the message, of this id is on its way to the server.
    #[must_use]
    pub fn guest_busy(&self, id: &str) -> bool {
        self.guest_share.busy.contains(id)
    }

    /// "Stop sharing" of the thread of this pane.
    pub fn stop_sharing(&mut self) {
        let shared = self.thread().and_then(|thread| {
            let share = thread.shared.as_ref()?;
            Some((thread.id.clone(), share.id.clone()))
        });
        if let Some((thread, share)) = shared {
            let command = self.new_id("command");
            let payload = guest_share::close(&command, &thread);
            self.answer_guest(share, payload, "Could not stop sharing");
        }
    }

    /// Whether it is another height than before.
    pub(crate) fn note_guest_height(&mut self, message: &str, height: f32) -> bool {
        let heights = &mut self.guest_share.heights;
        let before = heights.insert(message.to_owned(), height);
        before.is_none_or(|before| (before - height).abs() > 0.5)
    }

    /// At the end of the conversation of this pane the beginning of this message is out of sight: it
    /// and all that stands below it are taller than the pane.
    pub(crate) fn guest_message_is_long(&self, message: &str) -> bool {
        let share = self.thread().and_then(|thread| thread.shared.as_ref());
        let height = |id: &str| {
            let key = format!("{}:{id}", self.pane_key());
            self.guest_share.heights.get(&key).copied()
        };
        let from_here: f32 = { share.into_iter() }
            .flat_map(|share| share.waiting.iter())
            .skip_while(|one| one.id != message)
            .filter_map(|one| height(&one.id))
            .map(|height| height + AROUND)
            .sum();
        let missing = { self.missing_folder() }.and_then(|_| height(MISSING));
        let room = self.navigate.size.1;
        room > 0.0 && from_here + missing.unwrap_or(0.0) + crate::pill_view::ROOM > room
    }

    /// Whether the file of `key` is a guest's of a message, about which the owner still has to decide.
    pub(super) fn judges_file(&self, key: &(String, String)) -> bool {
        key.0.is_empty() && self.is_guests_file(&key.1)
    }

    /// This file came with a message of a guest that waits.
    pub(super) fn is_guests_file(&self, id: &str) -> bool {
        let here = self.of_all_panes(|main| {
            let share = main.thread().and_then(|thread| thread.shared.as_ref());
            let mut files = { share.into_iter() }
                .flat_map(|share| share.waiting.iter())
                .flat_map(|message| &message.attachments);
            files.any(|file| file["id"] == id)
        });
        here.contains(&true)
    }

    /// "Send" and "Dismiss" of a message that waits in the thread of this pane.
    pub fn resolve_guest_message(&mut self, message: &str, send: bool) {
        let thread = self.thread().filter(|thread| {
            let share = thread.shared.as_ref();
            share.is_some_and(|share| share.waiting.iter().any(|one| one.id == message))
        });
        let Some(thread) = thread.map(|thread| thread.id.clone()) else {
            return;
        };
        let command = self.new_id("command");
        let (payload, failed) = if send {
            let payload = guest_share::send(&command, &thread, message);
            (payload, "Could not send the guest message")
        } else {
            let payload = guest_share::dismiss(&command, &thread, message);
            (payload, "Could not dismiss the guest message")
        };
        self.answer_guest(message.to_owned(), payload, failed);
    }

    fn answer_guest(&mut self, id: String, payload: serde_json::Value, failed: &'static str) {
        if !self.can_answer_guests() || !self.guest_share.busy.insert(id.clone()) {
            return;
        }
        self.call(Call::command(payload), move |main, answer| {
            if let Err(refusal) = answer {
                main.guest_share.busy.remove(&id);
                main.notify(Notice::error(failed).text(refusal.text));
            }
        });
    }

    /// Whether this session may answer a guest is asked as soon as a thread that is shared shows.
    pub(super) fn follow_guest_share(&mut self) {
        if self.thread().is_some_and(|thread| thread.shared.is_some()) {
            self.ask_what_is_allowed();
        }
    }

    /// While a thread that is shared shows, and the question what this session may do had no answer:
    /// without one the buttons are missing. Asks again when the moment has come, and says when to
    /// look again.
    fn ask_again_for_guests(&mut self, now: Millis) -> Option<Millis> {
        let shared = |main: &Self| main.thread().is_some_and(|thread| thread.shared.is_some());
        let missing = self.check_failed() && self.hears_guests();
        if !missing || !self.of_panes(shared).contains(&true) {
            self.guest_share.ask_at = None;
            return None;
        }
        let at = *self.guest_share.ask_at.get_or_insert(now + ASK_AGAIN);
        if now < at {
            return Some(at);
        }
        self.guest_share.ask_at = None;
        self.check_again();
        self.ask_what_is_allowed();
        None
    }

    /// Whether something is drawn otherwise now, and when to look again: "Copied" is over, a link
    /// has expired, the session's rights are asked for again.
    pub(super) fn guest_share_tick(&mut self, now: Millis) -> (bool, Option<Millis>) {
        let ask = self.ask_again_for_guests(now);
        let before = std::mem::replace(&mut self.guest_share.now, now);
        let ends = self.of_panes(|main| main.thread()?.shared.as_ref()?.expires);
        let ends: Vec<Millis> = ends.into_iter().flatten().collect();
        let mut changed = ends.iter().any(|end| (before..now).contains(&(end - 1)));
        let copied = self
            .guest_share
            .dialog
            .as_mut()
            .map(|dialog| &mut dialog.copied);
        let copied = copied.and_then(|copied| {
            let over = copied.is_some_and(|until| until <= now);
            if over {
                *copied = None;
                changed = true;
            }
            *copied
        });
        let later = ends.into_iter().filter(|end| *end > now);
        (changed, later.chain(copied).chain(ask).min())
    }
}
