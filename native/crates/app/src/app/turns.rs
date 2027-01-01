//! What is done with a turn: plan mode, compacting, the queue, going back, forks: the state, and what
//! changes it.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;

use rune::TextEdit;
use serde_json::Value;
use talia_native_client::Call;
use talia_native_client::attached::{self, Attached};
use talia_native_client::browse::write_new;
use talia_native_client::commands::{self, Delivery};
use talia_native_client::connection::State as Connection;
use talia_native_client::places::files::{self, File};
use talia_native_client::send::{self, Picture};
use talia_native_client::side;
use talia_native_client::thread::task_line::TaskLine;
use talia_native_client::thread::{Kind, RunStatus};
use talia_native_client::timeline::Row;
use talia_native_client::turns::compact::{self, Asking};
use talia_native_client::turns::plan;
use talia_native_client::turns::queue;
use talia_native_client::unsent::Editing;
use talia_native_client::writing;

use super::Main;
use super::forks::Chat;
use super::notices::Notice;
use super::pasted::Place;

#[derive(Default)]
pub struct State {
    /// The plan whose list of actions is open, by its item.
    pub plan_menu: Option<String>,
    /// The path each plan was last saved to, by its item: offered again for that plan only, as
    /// saving replaces the file.
    saved_paths: HashMap<String, String>,
    /// What the last action on a plan did, by item, and whether it failed.
    pub(super) plan_said: HashMap<String, (String, bool)>,
    /// A request to compact is on its way.
    compacting: bool,
    /// By thread: the queued message being written anew.
    edits: HashMap<String, QueueEdit>,
    /// The threads of which all of a long queue is shown: the open one, and side chats beside it.
    pub queue_all: HashSet<String>,
    /// The queued messages that are shown in full, by message.
    pub queue_open: HashSet<String>,
    /// The queued message being dragged, and the place it would be dropped at.
    queue_drag: Option<(String, usize)>,
    pub banners: super::banners::State,
    /// The task list that stands open over the message field, by its plan.
    pub(super) task_line_open: Option<String>,
}

/// A queued message being written anew.
pub(super) struct QueueEdit {
    run: String,
    /// What it said when it was taken up.
    original: String,
    /// The text that is not in the field: the thread's own while the message is edited, and the
    /// edit while another thread is open. Of a side chat, which has a field of its own, it is
    /// always the chat's own.
    pub(super) aside: String,
    saving: bool,
    /// Of the files the message carries, those taken off in this edit, by their ids.
    removed: HashSet<String>,
}

/// Where the files and pictures that an edit adds are kept, as the web app keeps a draft of its
/// own for the edit: the thread's own message keeps what it has.
fn edit_key(thread: &str) -> String {
    format!("{thread}{MARK}")
}

const MARK: &str = "\u{241f}edit";

pub(super) fn is_edit_key(key: &str) -> bool {
    key.ends_with(MARK)
}

/// The keys wait in the field of the thread's other view, and the edit with them.
const KEYS_ELSEWHERE: &str = "Secure or remove the pending keys where a queued message is edited";

/// The web app's reason (`queuedRunEditBlockedReason`).
const ANSWER_FIRST: &str = "Answer the question to edit queued messages";

/// An edit of a queued message on its way.
struct Saving {
    thread: String,
    /// It is edited in the field of a side chat.
    beside: bool,
    run: String,
    text: String,
    removed: HashSet<String>,
    pictures: Vec<Picture>,
    files: Vec<File>,
}

/// The question where in the workspace to save a plan.
pub struct PlanSave {
    item: String,
    /// The folder it is saved under, of the thread that was open when it was asked.
    pub root: String,
    contents: String,
    /// The file's name, offered.
    pub name: String,
    pub path: TextEdit,
    pub saving: bool,
    pub error: Option<String>,
}

impl Main {
    /// Why the context cannot be compacted now, in the web app's words. `None` when it can.
    #[must_use]
    pub fn compact_unavailable(&self) -> Option<&'static str> {
        let provider = self
            .selection()
            .and_then(|selection| self.catalog().provider(&selection.instance_id));
        let supported = provider.is_some_and(|provider| {
            let mut commands = provider.provided.machine.commands.iter();
            commands.any(|command| command.name == "compact")
        });
        compact::unavailable(Asking {
            working: self.is_running(),
            pending: self.approvals().next().is_some() || self.question().is_some(),
            supported,
            compactable: self.thread().is_some_and(compact::has_conversation),
            other: self.turns.compacting
                || self.missing_folder().is_some()
                || !matches!(self.view.connection, Connection::Connected { .. }),
        })
    }

    /// Sends `/compact` by itself; what is typed stays.
    pub fn compact(&mut self) {
        let Some(thread) = self.thread_id().map(str::to_owned) else {
            return;
        };
        if self.compact_unavailable().is_some() {
            return;
        }
        let id = self.new_id("command");
        let message = commands::message(&id, &thread, compact::COMMAND, Delivery::Auto);
        self.turns.compacting = true;
        self.call(Call::command(message), move |main, answer| {
            main.turns.compacting = false;
            if let Err(refusal) = answer {
                // The server's reason, as the web app gives it.
                let why = if refusal.text.is_empty() {
                    "Failed to compact context.".to_owned()
                } else {
                    refusal.text
                };
                main.say(Some(&thread), why);
            }
        });
    }

    /// The queued run whose words are in the message field.
    #[must_use]
    pub fn editing_queued(&self) -> Option<&str> {
        self.editing_queued_of(None)
    }

    /// The same for the field of the side chat `side`, or of the open thread. So it is with every
    /// `side` here: a side chat has its own queue and its own field, and nothing else differs.
    #[must_use]
    pub fn editing_queued_of(&self, side: Option<&str>) -> Option<&str> {
        self.queued_edit(side).map(|edit| edit.run.as_str())
    }

    fn id_of(&self, side: Option<&str>) -> Option<String> {
        side.or_else(|| self.thread_id()).map(str::to_owned)
    }

    /// What is written in the field, or was before a question took it.
    fn edited_words(&self, side: Option<&str>) -> String {
        match side {
            Some(side) => self.side_chat(side).map_or_else(String::new, Chat::words),
            None => self.draft_words(),
        }
    }

    fn set_edited_words(&mut self, side: Option<&str>, words: &str) {
        match side {
            Some(side) => self.set_side_words(side, words),
            None => self.set_draft_words(words),
        }
    }

    /// The field is given to other words. What is open about a quote is the thread's.
    fn leave_quotes_of(&mut self, side: Option<&str>) {
        if side.is_none() {
            self.leave_quotes();
        }
    }

    /// Says something of the edit: over the thread's field, and over the window of a side chat's,
    /// which has no line for it.
    fn say_of_edit(&mut self, side: Option<&str>, words: &str) {
        match side {
            Some(_) => {
                self.notify(Notice::info(words));
            }
            None => self.notice = Some(words.to_owned()),
        }
    }

    pub(crate) fn saves_keys(&self, side: Option<&str>) -> bool {
        match side {
            Some(side) => self.is_saving_at(&Place::side(side)),
            None => self.is_saving_keys(),
        }
    }

    /// Where what is attached to `thread` goes: into the queued message that is edited, when one
    /// is.
    pub(super) fn attaching_to(&self, thread: &str) -> String {
        let beside = self.thread_id() != Some(thread) && self.queued_edit(Some(thread)).is_some();
        match beside || self.turns.edits.contains_key(thread) {
            true => edit_key(thread),
            false => self.attaching_to_answer(thread),
        }
    }

    /// Where the open edit keeps what it adds.
    #[must_use]
    pub fn edit_files(&self, side: Option<&str>) -> Option<String> {
        self.queued_edit(side)?;
        side.or_else(|| self.thread_id()).map(edit_key)
    }

    /// What the edited message carries on the server, and whether this edit takes it off.
    #[must_use]
    pub fn edited_attachments(&self, side: Option<&str>) -> Vec<(Attached, bool)> {
        let Some(edit) = self.queued_edit(side) else {
            return Vec::new();
        };
        let thread = self.view_of(side);
        let one = thread.and_then(|thread| thread.queued.iter().find(|one| one.run == edit.run));
        let Some(one) = one else {
            return Vec::new();
        };
        let all = attached::attached(&one.attachments).into_iter();
        all.map(|file| {
            let removed = edit.removed.contains(&file.id);
            (file, removed)
        })
        .collect()
    }

    /// Takes a file off the edited message, or puts it back. Nothing changes on the server until
    /// the edit is saved.
    pub fn toggle_edited_attachment(&mut self, side: Option<&str>, id: &str) {
        let off = (self.edited_attachments(side).into_iter()).find(|(file, _)| file.id == id);
        let Some((_, removed)) = off else {
            return;
        };
        if removed && !self.edit_files(side).is_some_and(|key| self.room_for(&key)) {
            return;
        }
        if let Some(edit) = self.queued_edit_mut(side)
            && !edit.removed.remove(id)
        {
            edit.removed.insert(id.to_owned());
        }
    }

    /// How many of the message's own files the edit of `key` still has.
    pub(super) fn kept_by_edit(&self, key: &str) -> usize {
        // The open thread's, or that of the side chat the key is of.
        let of = key.split_once(MARK).map(|(thread, _)| thread);
        let side = of.filter(|thread| self.queued_edit(Some(thread)).is_some());
        if self.edit_files(side).as_deref() != Some(key) {
            return 0;
        }
        let kept = self.edited_attachments(side).into_iter();
        kept.filter(|(_, removed)| !removed).count()
    }

    /// What the edit of `thread` added goes with the edit that is thrown away.
    fn drop_edit_files(&mut self, thread: &str) {
        self.drop_all_attached(&edit_key(thread));
    }

    /// All that is kept under this key goes.
    pub(super) fn drop_all_attached(&mut self, key: &str) {
        self.forget_coming(key);
        self.forget_foreign(key);
        self.field.take(key);
        let files = self.take_files(key);
        self.release_uploads(&files);
    }

    /// What was added to an edit that cannot be saved any more goes to the thread's own message.
    fn keep_edit_files(&mut self, thread: &str) {
        self.move_attached(&edit_key(thread), thread);
    }

    /// All that is kept under `key` goes to the message of `thread`.
    pub(super) fn move_attached(&mut self, key: &str, thread: &str) {
        let pictures = self.field.take(key);
        self.field.give_back(thread, pictures);
        let files = self.take_files(key);
        self.give_files_back(thread, files);
        // What is not here yet follows.
        self.move_coming(key, thread);
        self.move_viewed(key, thread);
        self.move_foreign(key, thread);
        let waiting = self.unsent.uploads.iter_mut();
        for (of, _) in waiting.filter(|(of, _)| of == key) {
            thread.clone_into(of);
        }
    }

    /// Something the open edit adds is not at the server yet.
    #[must_use]
    pub fn edit_is_adding(&self, side: Option<&str>) -> bool {
        self.edit_files(side)
            .is_some_and(|key| self.adding_to(&key))
    }

    pub(super) fn adding_to(&self, key: &str) -> bool {
        self.pictures_coming(key) > 0 || self.files_coming(key) > 0 || !self.files_ready_of(key)
    }

    /// The message of `key` holds a file or a picture, or one is on its way to it.
    pub(super) fn has_attached(&self, key: &str) -> bool {
        !self.pictures_for(key).is_empty()
            || !self.files_for(key).is_empty()
            || self.pictures_coming(key) > 0
            || self.files_coming(key) > 0
    }

    fn queued_edit(&self, side: Option<&str>) -> Option<&QueueEdit> {
        match side {
            Some(side) => self.side_chat(side)?.edit.as_ref(),
            None => self.turns.edits.get(self.thread_id()?),
        }
    }

    fn queued_edit_mut(&mut self, side: Option<&str>) -> Option<&mut QueueEdit> {
        let thread = self.id_of(side)?;
        self.edit_of(&thread, side.is_some())
    }

    /// The edit in `thread`, which need not be the open one: an answer comes late.
    fn edit_of(&mut self, thread: &str, beside: bool) -> Option<&mut QueueEdit> {
        match beside {
            true => self.side_edit(thread)?.as_mut(),
            false => self.turns.edits.get_mut(thread),
        }
    }

    /// Whether the queued message `run` of `thread` is edited, in whichever view of that thread.
    pub(super) fn is_edited(&self, thread: &str, run: &str) -> bool {
        let aside = self.side_chat(thread).and_then(|chat| chat.edit.as_ref());
        let here = |main: &Self| {
            let edit = main.turns.edits.get(thread);
            edit.is_some_and(|edit| edit.run == run)
        };
        aside.is_some_and(|edit| edit.run == run) || self.of_all_panes(here).contains(&true)
    }

    /// A thread has one edit, also where it can be read in two places: as a side chat, and in the
    /// main view. The edit that the other place has comes here with its words and what was taken
    /// off; what it added is kept by thread. The other field gets its own words back. False when
    /// that edit has to stay: it is being saved, or keys wait in its field, which are the field's.
    fn take_edit_over(&mut self, side: Option<&str>) -> bool {
        let Some(thread) = self.id_of(side) else {
            return true;
        };
        // A side chat that is not read yet has no field for it.
        if side.is_some_and(|side| self.side_chat(side).is_none()) {
            return true;
        }
        if self.keys_hold_edit(side) {
            return false;
        }
        let (own, mut found, mut saving) = (self.pane(), None, false);
        if side.is_none()
            && let Some(edit) = self.side_edit(&thread).and_then(|place| {
                saving = place.as_ref().is_some_and(|edit| edit.saving);
                place.take_if(|edit| !edit.saving)
            })
        {
            let words = self.edited_words(Some(&thread));
            self.set_side_words(&thread, &edit.aside);
            found = Some((edit, words));
        }
        self.every_pane(|main| {
            let this = side.is_none() && main.pane() == own;
            let Some(edit) = main.turns.edits.get(&thread).filter(|_| !this) else {
                return;
            };
            if edit.saving {
                saving = true;
                return;
            }
            let Some(mut edit) = main.turns.edits.remove(&thread) else {
                return;
            };
            let words = if main.selected.as_ref() == Some(&thread) {
                let words = main.draft_words();
                main.leave_quotes();
                main.set_draft_words(&edit.aside);
                words
            } else {
                std::mem::take(&mut edit.aside)
            };
            found = Some((edit, words));
        });
        if let Some((edit, words)) = found {
            let aside = self.edited_words(side);
            self.put_queued_edit(side, thread, QueueEdit { aside, ..edit });
            self.set_edited_words(side, &words);
        }
        !saving
    }

    /// Whether the edit that the thread's other view has must stay there: keys wait in that field
    /// or are being saved, and what is saved is written into it.
    fn keys_hold_edit(&self, side: Option<&str>) -> bool {
        let Some(thread) = self.id_of(side) else {
            return false;
        };
        let (edited, place) = if side.is_some() {
            let here = |main: &Self| main.turns.edits.contains_key(&thread);
            let edited = self.of_all_panes(here).contains(&true);
            (edited, Place::message(&thread))
        } else {
            let edit = self.side_chat(&thread).and_then(|chat| chat.edit.as_ref());
            (edit.is_some(), Place::side(&thread))
        };
        edited && (!self.keys_at(&place).is_empty() || self.is_saving_at(&place))
    }

    /// The edit goes with the person: into this view of the thread once the other one is gone from
    /// the screen.
    pub(super) fn follow_queued_edit(&mut self, side: Option<&str>) {
        let Some(thread) = self.id_of(side) else {
            return;
        };
        let elsewhere = match side {
            // The field is the answer's while a question waits.
            Some(side) => self.pane_of(side).is_some() || self.side_asked(side).is_some(),
            None => self.shows_side(&thread),
        };
        // What is saved here is written into the words that are here.
        if !elsewhere && self.queued_edit(side).is_none() && !self.saves_keys(side) {
            self.take_edit_over(side);
        }
    }

    fn take_queued_edit(&mut self, side: Option<&str>) -> Option<QueueEdit> {
        let thread = self.id_of(side)?;
        match side {
            Some(_) => self.side_edit(&thread)?.take(),
            None => self.turns.edits.remove(&thread),
        }
    }

    fn put_queued_edit(&mut self, side: Option<&str>, thread: String, edit: QueueEdit) {
        match side {
            Some(_) => {
                if let Some(place) = self.side_edit(&thread) {
                    *place = Some(edit);
                }
            }
            None => {
                self.turns.edits.insert(thread, edit);
            }
        }
    }

    /// The thread's own words, while a queued message has the field.
    pub(super) fn own_words_while_editing(&self) -> Option<&str> {
        self.queued_edit(None).map(|edit| edit.aside.as_str())
    }

    /// [`Main::own_words_while_editing`], to be changed.
    pub(super) fn kept_while_editing(&mut self) -> Option<&mut String> {
        self.queued_edit_mut(None).map(|edit| &mut edit.aside)
    }

    /// Why queued messages cannot be edited now, in the web app's words.
    #[must_use]
    pub fn edit_blocked(&self, side: Option<&str>) -> Option<&'static str> {
        if self.keys_hold_edit(side) {
            return Some(KEYS_ELSEWHERE);
        }
        let Some(side) = side else {
            // The field stays while a key in it is saved.
            return self.keys_block().filter(|_| self.is_saving_keys());
        };
        // An answer is written in the same field there.
        if self.side_asked(side).is_some() {
            return Some(ANSWER_FIRST);
        }
        let place = Place::side(side);
        { self.keys_block_at(&place) }.filter(|_| self.is_saving_at(&place))
    }

    /// Of a thread that is gone.
    pub(super) fn forget_queued_edit(&mut self, thread: &str) {
        self.turns.edits.remove(thread);
        self.drop_edit_files(thread);
    }

    /// What this pane's edits of queued messages hold, by thread: to be kept on the disk.
    pub(super) fn queued_edits(&self) -> Vec<(String, Editing)> {
        let edits = self.turns.edits.iter().map(|(thread, edit)| {
            let text = if self.selected.as_ref() == Some(thread) {
                self.draft_words()
            } else {
                edit.aside.clone()
            };
            let kept = Editing {
                run: edit.run.clone(),
                original: edit.original.clone(),
                text,
            };
            (thread.clone(), kept)
        });
        edits.collect()
    }

    /// Another screen takes this one's place: the edits wait for it to have the queue, and the
    /// field gets the thread's own words back.
    pub(super) fn put_queued_edits_aside(&mut self) {
        let edits = self.queued_edits();
        self.end_queued_edit(None);
        self.turns.edits.clear();
        self.unsent.edits.extend(edits);
    }

    /// The same of the side chats' edits.
    pub(super) fn side_edits(&self) -> Vec<(String, Editing)> {
        let chats = self.side_fields().filter_map(|(thread, chat)| {
            let edit = chat.edit.as_ref()?;
            let kept = Editing {
                run: edit.run.clone(),
                original: edit.original.clone(),
                text: chat.words(),
            };
            Some((thread.clone(), kept))
        });
        chats.collect()
    }

    pub(super) fn put_side_edits_aside(&mut self) {
        let edits = self.side_edits();
        for (thread, _) in &edits {
            self.end_queued_edit(Some(thread));
        }
        self.unsent.edits.extend(edits);
    }

    /// An edit that was kept comes back once the thread's queue is here: into the queued message
    /// while that still waits, else into the field.
    fn restore_queued_edit(&mut self, side: Option<&str>) {
        // The field of a side chat is the answer's while a question waits.
        if self.queued_edit(side).is_some()
            || side.is_some_and(|side| self.side_asked(side).is_some())
        {
            return;
        }
        let Some(thread) = self.view_of(side) else {
            return;
        };
        if !thread.loaded || Some(thread.id.as_str()) != side.or_else(|| self.thread_id()) {
            return;
        }
        let id = thread.id.clone();
        let Some(kept) = self.unsent.edits.get(&id) else {
            return;
        };
        let mut queued = thread.queued.iter();
        let queued = queued.find(|one| one.run == kept.run && one.editable);
        // It says this already, and nothing was added: the edit was saved.
        let key = edit_key(&id);
        let added = !self.pictures_for(&key).is_empty() || !self.files_for(&key).is_empty();
        let saved = !added && queued.is_some_and(|one| one.text.trim() == kept.text.trim());
        let waits = queued.is_some();
        let Some(kept) = self.unsent.edits.remove(&id) else {
            return;
        };
        if saved {
            return;
        }
        if waits {
            self.finish_recording_before_edit(&id);
            let edit = QueueEdit {
                run: kept.run,
                original: kept.original,
                aside: self.edited_words(side),
                saving: false,
                removed: HashSet::new(),
            };
            self.put_queued_edit(side, id, edit);
            self.set_edited_words(side, &kept.text);
            return;
        }
        self.keep_edit_files(&id);
        if added || kept.text.trim() != kept.original.trim() {
            self.put_back(&id, kept.text);
            // What went with the queued message went with it: its chips would name nothing.
            self.follow_chips(&id);
            self.say_of_edit(side, "Your unsaved edit was kept in the composer.");
        }
    }

    /// Takes a queued message's words into the field; the thread's own are kept aside.
    pub fn edit_queued(&mut self, run: &str) {
        self.edit_queued_of(None, run);
    }

    /// The same for the queue and the field of the side chat `side`, or of the open thread.
    pub fn edit_queued_of(&mut self, side: Option<&str>, run: &str) {
        if self.edit_blocked(side).is_some() || self.queued_edit(side).is_some_and(|e| e.saving) {
            return;
        }
        if self.queued_edit(side).is_none() {
            // Begun in the other view of the thread: it goes on here.
            if !self.take_edit_over(side) || self.editing_queued_of(side) == Some(run) {
                return;
            }
        }
        self.cancel_queued_edit_of(side);
        self.leave_quotes_of(side);
        let Some(thread) = self.view_of(side) else {
            return;
        };
        let Some(one) = thread
            .queued
            .iter()
            .find(|one| one.run == run && one.editable)
        else {
            return;
        };
        let (thread, text) = (thread.id.clone(), one.text.clone());
        self.finish_recording_before_edit(&thread);
        // What an edit added that was never seen again, after the app ended.
        self.keep_edit_files(&thread);
        let edit = QueueEdit {
            run: run.to_owned(),
            original: text.clone(),
            aside: self.edited_words(side),
            saving: false,
            removed: HashSet::new(),
        };
        self.put_queued_edit(side, thread, edit);
        self.set_edited_words(side, &text);
    }

    /// Changes the words of the open edit of the queued message `run`, wherever it is: in a
    /// pane's field, beside it, or kept until the queue is here. False when it is open no more.
    pub(super) fn change_queued_edit(
        &mut self,
        thread: &str,
        run: &str,
        change: impl Fn(&str) -> String,
    ) -> bool {
        let mut changed = false;
        self.every_pane(|main| {
            let open = main.turns.edits.get(thread);
            if changed || !open.is_some_and(|edit| edit.run == run) {
                return;
            }
            if main.selected.as_deref() == Some(thread) {
                let words = change(&main.draft_words());
                main.set_draft_words(&words);
            } else if let Some(edit) = main.turns.edits.get_mut(thread) {
                edit.aside = change(&edit.aside);
            }
            changed = true;
        });
        let aside = self.side_chat(thread).and_then(|chat| chat.edit.as_ref());
        if !changed && aside.is_some_and(|edit| edit.run == run) {
            let words = change(&self.edited_words(Some(thread)));
            self.set_side_words(thread, &words);
            changed = true;
        }
        let kept = self.unsent.edits.get_mut(thread);
        if let Some(kept) = kept.filter(|kept| !changed && kept.run == run) {
            kept.text = change(&kept.text);
            changed = true;
        }
        changed
    }

    /// Leaves the message as it was and puts the thread's own words back.
    pub fn cancel_queued_edit(&mut self) {
        self.cancel_queued_edit_of(None);
    }

    pub fn cancel_queued_edit_of(&mut self, side: Option<&str>) {
        if self.queued_edit(side).is_none_or(|edit| edit.saving) || self.saves_keys(side) {
            return;
        }
        if let Some(edit) = self.take_queued_edit(side) {
            if let Some(thread) = self.id_of(side) {
                self.drop_edit_files(&thread);
            }
            self.leave_quotes_of(side);
            self.set_edited_words(side, &edit.aside);
        }
    }

    /// The thread's own words go back into the field, also while the edit is being saved: the
    /// screen is replaced, and what the field holds goes with the thread.
    pub(super) fn end_queued_edit(&mut self, side: Option<&str>) {
        if let Some(edit) = self.take_queued_edit(side) {
            self.leave_quotes_of(side);
            self.set_edited_words(side, &edit.aside);
        }
    }

    /// What Send does while a queued message is edited.
    pub(super) fn save_queued_edit(&mut self, side: Option<&str>) {
        let words = self.edited_words(side);
        // A queued message stays in its thread, so saving `/side` would send it there.
        if side::parse(&words).is_some() {
            let why = "A queued message can't move to a side chat. \
                       Remove /side or /btw to save it.";
            self.notify(Notice::warning("Queued message not updated").text(why));
            return;
        }
        let text = writing::as_sent(&words).trim().to_owned();
        let Some(thread) = self.id_of(side) else {
            return;
        };
        if self.queued_edit(side).is_none_or(|edit| edit.saving) || text.is_empty() {
            return;
        }
        let key = edit_key(&thread);
        self.renew_files_of(&key);
        let pictures = self.pictures_for(&key).to_vec();
        let files = self.files_for(&key).to_vec();
        let Some(edit) = self.queued_edit(side) else {
            return;
        };
        let (run, removed) = (edit.run.clone(), edit.removed.clone());
        // Also what is still on its way: it is not thrown away as if nothing had been done.
        let changed = !removed.is_empty() || self.has_attached(&key);
        if !changed && text == edit.original.trim() {
            self.cancel_queued_edit_of(side);
            return;
        }
        if self.adding_to(&key) {
            let why = "Wait for the uploads, or retry or remove the ones that failed.";
            self.say_of_edit(side, why);
            return;
        }
        let thread_shown = self.view_of(side);
        let one = thread_shown.and_then(|shown| shown.queued.iter().find(|one| one.run == run));
        let Some(one) = one else {
            return;
        };
        let message = one.message.clone();
        // Left out while nothing of them changes: the server keeps what the message has.
        let kept = changed.then(|| {
            let all = one.attachments.iter();
            let kept =
                all.filter(|file| !(file["id"].as_str()).is_some_and(|id| removed.contains(id)));
            kept.cloned().collect::<Vec<Value>>()
        });
        if let Some(edit) = self.queued_edit_mut(side) {
            edit.saving = true;
        }
        if side.is_none() {
            self.notice = None;
        }
        let saving = Saving {
            thread,
            beside: side.is_some(),
            run,
            text,
            removed,
            pictures,
            files,
        };
        if saving.pictures.is_empty() {
            self.send_queued_edit(saving, kept, Value::Null);
            return;
        }
        let ask = send::persist(&saving.thread, &message, &saving.pictures);
        self.call(ask, move |main, answer| {
            let stored = answer
                .ok()
                .and_then(|mut answer| answer.get_mut("attachments").map(Value::take));
            match stored {
                Some(stored) => {
                    let stored = send::with_sources(stored, &saving.pictures);
                    main.send_queued_edit(saving, kept, stored);
                }
                None => main.queued_edit_failed(&saving),
            }
        });
    }

    /// The command of an edit, with what it adds already at the server.
    fn send_queued_edit(&mut self, saving: Saving, kept: Option<Vec<Value>>, stored: Value) {
        let all = kept.map(|mut all| {
            if let Value::Array(stored) = stored {
                all.extend(stored);
            }
            files::with(Value::Array(all), &saving.files)
        });
        let id = self.new_id("command");
        let command = queue::edit(&id, &saving.thread, &saving.run, &saving.text, all);
        self.call(Call::command(command), move |main, answer| {
            if answer.is_err() {
                main.queued_edit_failed(&saving);
            } else {
                main.queued_edit_saved(saving);
            }
        });
    }

    fn queued_edit_failed(&mut self, saving: &Saving) {
        let edit = self.edit_of(&saving.thread, saving.beside);
        if let Some(edit) = edit.filter(|edit| edit.run == saving.run) {
            edit.saving = false;
            let said = "Could not save the edited queued message.";
            if saving.beside {
                self.notify(Notice::error(said));
            } else {
                self.say(Some(&saving.thread), said);
            }
        }
    }

    fn queued_edit_saved(&mut self, saving: Saving) {
        let Saving {
            thread,
            beside,
            run,
            text,
            removed,
            pictures,
            files,
        } = saving;
        let side = beside.then_some(thread.as_str());
        let edit = self.edit_of(&thread, beside);
        let Some(edit) = edit.filter(|edit| edit.run == run) else {
            return;
        };
        edit.saving = false;
        edit.removed.retain(|id| !removed.contains(id));
        let mut newer = !edit.removed.is_empty();
        // What the message has now is no longer waiting to be added.
        let key = edit_key(&thread);
        let mut left = self.field.take(&key);
        left.retain(|one| {
            !pictures
                .iter()
                .any(|sent| Arc::ptr_eq(&sent.bytes, &one.bytes))
        });
        let mut left_files = self.take_files(&key);
        left_files.retain(|one| !files.iter().any(|sent| sent.tag == one.tag));
        // And what was added while it was saved is still to be saved, also before it is here.
        newer |= !left.is_empty() || !left_files.is_empty();
        newer |= self.pictures_coming(&key) > 0 || self.files_coming(&key) > 0;
        self.field.give_back(&key, left);
        self.give_files_back(&key, left_files);
        let shown = beside || self.thread_id() == Some(thread.as_str());
        // While another thread is open the edit's words are kept beside its field.
        let words = if shown {
            self.edited_words(side)
        } else {
            self.turns.edits[&thread].aside.clone()
        };
        if newer || writing::as_sent(&words).trim() != text {
            // What was done while it was saved stays, to be saved again.
            if let Some(edit) = self.edit_of(&thread, beside) {
                edit.original = text;
            }
            if shown {
                let said = "The earlier edit was saved. Review your newer changes and save again.";
                self.say_of_edit(side, said);
            }
        } else if shown {
            self.end_queued_edit(side);
        } else {
            // Saved while another thread is open: its own words are still in the drafts.
            self.turns.edits.remove(&thread);
        }
    }

    /// Puts the field's text aside and takes the other one, for the thread of the edit: when it
    /// is left and when it is come back to.
    pub(super) fn swap_queued_edit(&mut self) {
        if self.editing_queued().is_none() {
            return;
        }
        let shown = self.draft_words();
        let kept = self.queued_edit_mut(None);
        let Some(taken) = kept.map(|edit| std::mem::replace(&mut edit.aside, shown)) else {
            return;
        };
        self.set_draft_words(&taken);
    }

    /// The message started or was taken away from elsewhere: what was written anew is kept if
    /// the field has nothing of its own, and said to be lost if not.
    pub(super) fn watch_queued_edit(&mut self, side: Option<&str>) {
        self.follow_queued_edit(side);
        self.restore_queued_edit(side);
        let gone = self.queued_edit(side).is_some_and(|edit| {
            let open = side.or_else(|| self.thread_id());
            let thread = self
                .view_of(side)
                .filter(|thread| Some(thread.id.as_str()) == open);
            !edit.saving
                && thread.is_some_and(|thread| {
                    thread.loaded && thread.queued.iter().all(|one| one.run != edit.run)
                })
        });
        if !gone {
            return;
        }
        let Some(thread) = self.id_of(side) else {
            return;
        };
        let Some(edit) = self.take_queued_edit(side) else {
            return;
        };
        // What was taken off or added is as much of the edit as its words are.
        let changed = !edit.removed.is_empty()
            || self.has_attached(&edit_key(&thread))
            || self.edited_words(side).trim() != edit.original.trim();
        if changed && edit.aside.is_empty() && !self.has_attached(&thread) {
            self.keep_edit_files(&thread);
            self.lost_queued_edit(&thread, true);
            return;
        }
        self.drop_edit_files(&thread);
        self.set_edited_words(side, &edit.aside);
        if changed {
            self.lost_queued_edit(&thread, false);
        }
    }

    /// The web app's message of an edit whose queued message is gone.
    fn lost_queued_edit(&mut self, thread: &str, kept: bool) {
        let row = self.view.shell.thread(thread);
        let of = row.map_or_else(String::new, |row| format!(" in “{}”", row.title));
        let fate = if kept {
            "kept in the composer"
        } else {
            "discarded"
        };
        let title = "Queued message is no longer queued";
        let notice = if kept {
            Notice::info(title)
        } else {
            Notice::warning(title)
        };
        self.notify(notice.text(format!("Your unsaved edit{of} was {fate}.")));
    }

    /// "Send now": into the turn that runs, or with nothing running as a turn of its own.
    pub fn send_queued(&mut self, side: Option<&str>, run: &str) {
        let Some(thread) = self.view_of(side).filter(|_| !self.lacks_folder(side)) else {
            return;
        };
        let mut queued = thread.queued.iter();
        if queued.any(|one| one.run == run && self.stop_blocks(side, one)) {
            return;
        }
        let active = thread
            .runs
            .iter()
            .any(|run| run.status == RunStatus::Running);
        if active {
            self.queued(side, run, true);
            return;
        }
        let thread = thread.id.clone();
        let id = self.new_id("command");
        self.queue_command(
            side,
            queue::start(&id, &thread, run),
            "Could not send queued message",
        );
    }

    /// Whether nothing can be sent for want of the thread's folder. Of a side chat that is not looked
    /// at, as its own field sends all the same: the server says it.
    pub(crate) fn lacks_folder(&self, side: Option<&str>) -> bool {
        side.is_none() && self.missing_folder().is_some()
    }

    /// One place up or down the queue.
    pub fn move_queued(&mut self, side: Option<&str>, run: &str, down: bool) {
        let Some(thread) = self.view_of(side) else {
            return;
        };
        let queue = self.waiting_queue(side);
        let runs: Vec<&str> = queue.iter().map(|one| one.run.as_str()).collect();
        let at = runs.iter().position(|one| *one == run);
        let Some(before) = at.and_then(|at| queue::moved(&runs, at, down)) else {
            return;
        };
        let (thread, before) = (thread.id.clone(), before.map(str::to_owned));
        let id = self.new_id("command");
        let command = queue::reorder(&id, &thread, run, before.as_deref());
        self.queue_command(side, command, "Could not move the queued message");
    }

    /// The line of the agent's task list over the message field. A turn that is over loses it
    /// while the next message is on its way.
    #[must_use]
    pub fn task_line(&self) -> Option<&TaskLine> {
        let thread = self.thread()?;
        let line = thread.task_line.as_ref()?;
        (!line.settled || self.sending_words(&thread.id).next().is_none()).then_some(line)
    }

    /// Whether the line's list stands open.
    #[must_use]
    pub fn task_line_is_open(&self, plan: &str) -> bool {
        self.turns.task_line_open.as_deref() == Some(plan)
    }

    pub fn toggle_task_line(&mut self, plan: &str) {
        self.turns.task_line_open = (!self.task_line_is_open(plan)).then(|| plan.to_owned());
    }

    /// The queued message being dragged and the place it would be dropped at.
    #[must_use]
    pub fn dragged_queued(&self) -> Option<(&str, usize)> {
        let (run, to) = self.turns.queue_drag.as_ref()?;
        Some((run, *to))
    }

    /// Shows the queued message at place `to` while it is dragged there.
    pub fn drag_queued(&mut self, run: &str, to: usize) {
        self.turns.queue_drag = Some((run.to_owned(), to));
    }

    /// Ends a drag: with `keep` the message is moved to where it was shown.
    pub fn drop_queued(&mut self, side: Option<&str>, keep: bool) {
        let Some((run, to)) = self.turns.queue_drag.take().filter(|_| keep) else {
            return;
        };
        let Some(thread) = self.view_of(side) else {
            return;
        };
        let queue = self.waiting_queue(side);
        let runs: Vec<&str> = queue.iter().map(|one| one.run.as_str()).collect();
        let at = runs.iter().position(|one| *one == run);
        let Some(before) = at.and_then(|at| queue::dropped(&runs, at, to)) else {
            return;
        };
        let (thread, before) = (thread.id.clone(), before.map(str::to_owned));
        let id = self.new_id("command");
        let command = queue::reorder(&id, &thread, &run, before.as_deref());
        self.queue_command(side, command, "Could not move the queued message");
    }

    fn queue_command(&mut self, side: Option<&str>, command: Value, failed: &'static str) {
        // That line is the thread's.
        if side.is_none() {
            self.notice = None;
        }
        self.call(Call::command(command), move |main, answer| {
            if let Err(refusal) = answer {
                main.notify(Notice::error(failed).text(refusal.text));
            }
        });
    }

    fn plan_text(&self, id: &str) -> Option<&str> {
        self.rows.iter().find_map(|entry| match &entry.row {
            Row::Item(item) if item.id == id => match &item.kind {
                Kind::Plan { text, .. } => Some(text.as_str()),
                _ => None,
            },
            _ => None,
        })
    }

    pub fn open_plan_menu(&mut self, id: &str) {
        let same = self.turns.plan_menu.as_deref() == Some(id);
        self.turns.plan_menu = (!same).then(|| id.to_owned());
    }

    /// What "Copy to clipboard" copies; the list is closed.
    pub fn take_plan_to_copy(&mut self) -> Option<String> {
        let id = self.turns.plan_menu.take()?;
        self.plan_text(&id).map(plan::export)
    }

    pub fn download_plan(&mut self, folder: &Path) {
        let Some(id) = self.turns.plan_menu.take() else {
            return;
        };
        let Some(text) = self.plan_text(&id) else {
            return;
        };
        let said = match write_new(
            folder,
            &plan::file_name(text),
            plan::export(text).as_bytes(),
        ) {
            Ok(path) => (format!("Downloaded to {}", path.display()), false),
            Err(error) => (format!("Could not download plan: {error}"), true),
        };
        self.plan_said(id, said);
    }

    fn workspace(&self) -> Option<&str> {
        let cwd = self.thread_row().map(|row| row.cwd.as_str())?;
        (!cwd.is_empty()).then_some(cwd)
    }

    /// Whether "Save to workspace" has somewhere to save.
    #[must_use]
    pub fn can_save_plan(&self) -> bool {
        self.workspace().is_some()
    }

    pub fn ask_where_to_save_plan(&mut self) {
        let Some(id) = self.turns.plan_menu.take() else {
            return;
        };
        let (Some(root), Some(text)) = (self.workspace(), self.plan_text(&id)) else {
            return;
        };
        let Some(thread) = self.thread_id().map(str::to_owned) else {
            return;
        };
        let (name, contents, root) = (plan::file_name(text), plan::export(text), root.to_owned());
        let path = self.turns.saved_paths.get(&id).unwrap_or(&name);
        let save = PlanSave {
            path: TextEdit::new(path.as_str()),
            item: id,
            root,
            contents,
            name,
            saving: false,
            error: None,
        };
        self.plan_saves.insert(thread, save);
    }

    /// The question of the open thread. That of another one waits until it is open again.
    #[must_use]
    pub fn plan_save(&self) -> Option<&PlanSave> {
        self.plan_saves.get(self.thread_id()?)
    }

    pub fn plan_save_mut(&mut self) -> Option<&mut PlanSave> {
        let thread = self.thread_id()?.to_owned();
        self.plan_saves.get_mut(&thread)
    }

    /// Not while the file is written.
    pub fn close_plan_save(&mut self) {
        if self.plan_save().is_some_and(|save| !save.saving)
            && let Some(thread) = self.thread_id().map(str::to_owned)
        {
            self.plan_saves.remove(&thread);
        }
    }

    pub fn save_plan(&mut self) {
        let Some(thread) = self.thread_id().map(str::to_owned) else {
            return;
        };
        let Some(save) = self.plan_saves.get_mut(&thread) else {
            return;
        };
        if save.saving {
            return;
        }
        let path = save.path.text.trim().to_owned();
        if path.is_empty() {
            save.error = Some("Enter a workspace path".to_owned());
            return;
        }
        save.saving = true;
        save.error = None;
        let payload = plan::write_file(&save.root, &path, &save.contents);
        let item = save.item.clone();
        let typed = save.path.text.to_string();
        self.turns.saved_paths.insert(item.clone(), typed);
        self.call(
            Call::change("projects.writeFile", payload),
            move |main, answer| main.plan_saved(&thread, item, answer),
        );
    }

    fn plan_saved(
        &mut self,
        thread: &str,
        item: String,
        answer: Result<Value, talia_native_client::Refusal>,
    ) {
        // One save at a time for a thread: the question stays until the answer is here.
        match answer {
            Ok(saved) => {
                self.plan_saves.remove(thread);
                let path = saved["relativePath"].as_str().unwrap_or_default();
                let words = format!("Plan saved to workspace: {path}");
                self.plan_said(item, (words, false));
            }
            Err(refusal) => {
                let why = format!("Could not save plan. {}", refusal.text);
                if let Some(save) = self.plan_saves.get_mut(thread) {
                    save.saving = false;
                    save.error = Some(why.clone());
                }
                if !self.is_in_sight(thread) {
                    self.say(None, why);
                }
            }
        }
    }

    fn plan_said(&mut self, item: String, said: (String, bool)) {
        self.turns.plan_said.insert(item, said);
        self.refold();
    }
}
