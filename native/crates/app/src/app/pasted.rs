//! Keys that were pasted into the message field, or typed into "Add a secret". They wait here,
//! beside the field and never in it: what is in the field is written to disk. Securing one saves
//! it on the server and puts its reference into the message.
//!
//! The keys are of a thread, not of a pane: whichever pane shows the thread shows them.

use std::collections::HashMap;

use rune::TextEdit;
use talia_native_client::pasted::{self, NameProblem};

use super::{Main, PaneId};
use super::quotes::written_before;
use crate::app::notices::Notice;

const FAILED: &str = "Could not secure all keys. Try again.";

/// A key that waits. Never printed: it has no `Debug`.
pub struct Key {
    pub(crate) id: u64,
    thread: String,
    value: String,
    /// The line it was pasted on, which "Paste as is" puts back.
    line: String,
    pub(crate) name: String,
    /// The name as it is being changed on the key's card.
    pub(crate) rename: TextEdit,
    pub(crate) shown: bool,
    /// "Paste as is" was pressed and waits for a yes.
    pub(crate) confirming: bool,
}

impl Key {
    pub(crate) fn value(&self) -> &str {
        &self.value
    }

    /// The value with all but its end hidden.
    pub(crate) fn mask(&self) -> String {
        let end = self.value.char_indices().rev().nth(3);
        format!("•••• •••• {}", &self.value[end.map_or(0, |(at, _)| at)..])
    }
}

/// The "Add a secret" dialog.
pub struct Dialog {
    thread: String,
    pub(crate) value: TextEdit,
    pub(crate) name: TextEdit,
    /// The name the value gave last; another one in the field was typed.
    auto: String,
    taken: Vec<String>,
    at: InsertAt,
}

impl Dialog {
    pub(crate) fn problem(&self) -> Option<NameProblem> {
        let name = &self.name.text;
        let taken = self.taken.iter().map(String::as_str);
        (!name.is_empty())
            .then(|| pasted::name_problem(name, taken))
            .flatten()
    }

    pub(crate) fn can_add(&self) -> bool {
        let value = self.value.text.trim();
        !value.is_empty()
            && value.encode_utf16().count() <= pasted::LONGEST
            && !self.name.text.is_empty()
            && self.problem().is_none()
    }
}

/// Where the reference of a typed key goes, while the message is as it was.
#[derive(Clone)]
struct InsertAt {
    words: String,
    at: usize,
}

#[derive(Default)]
pub struct State {
    keys: Vec<Key>,
    last: u64,
    /// The key whose card is open.
    pub(crate) open: Option<u64>,
    pub(crate) dialog: Option<Dialog>,
    /// The choice between files and a secret is open.
    pub(crate) attach_menu: Option<PaneId>,
    /// The threads whose keys are being saved. With each, where a key added meanwhile is to go.
    saving: HashMap<String, Option<Option<InsertAt>>>,
}

impl State {
    fn key(&mut self, id: u64) -> Option<&mut Key> {
        self.keys.iter_mut().find(|key| key.id == id)
    }

    fn add(&mut self, thread: &str, name: String, value: String, line: String) {
        self.last += 1;
        self.keys.push(Key {
            id: self.last,
            thread: thread.to_owned(),
            rename: TextEdit::new(""),
            value,
            line,
            name,
            shown: false,
            confirming: false,
        });
    }

    fn of<'a>(&'a self, thread: &'a str) -> impl Iterator<Item = &'a Key> {
        self.keys.iter().filter(move |key| key.thread == thread)
    }
}

impl Main {
    /// The server saves keys that are pasted.
    pub(crate) fn can_store_keys(&self) -> bool {
        self.settings.config().value()["pastedSecretFiles"] == true
    }

    /// A pasted key is kept out of the field. Also while the server has not yet said whether it
    /// saves keys: the field is written to disk.
    fn holds_keys(&self) -> bool {
        !self.settings.config().loaded() || self.can_store_keys()
    }

    /// Takes the keys out of a paste. False where there is none, and the field pastes as ever.
    pub(crate) fn paste_keys(&mut self, text: &str) -> bool {
        if !self.holds_keys() {
            return false;
        }
        let Some(thread) = self.thread_id().map(str::to_owned) else {
            return false;
        };
        let Some(paste) = pasted::detect_lines(text, |_| false) else {
            return false;
        };
        for line in paste.lines {
            let secret = line.secret;
            self.pasted
                .add(&thread, secret.name, secret.value, line.text);
        }
        let (from, to) = self.draft.range();
        if !paste.rest.is_empty() || from != to {
            self.draft.insert(&paste.rest);
            self.chips_for_links();
        }
        true
    }

    /// The message of a thread, wherever it is.
    fn words_of(&self, thread: &str) -> String {
        match self.pane_of(thread) {
            Some(pane) => self.with_pane(pane, Self::draft_words),
            None => self.drafts.get(thread).cloned(),
        }
        .unwrap_or_default()
    }

    fn set_words_of(&mut self, thread: &str, words: String) {
        match self.pane_of(thread) {
            Some(pane) => {
                self.in_pane(pane, |main| main.set_draft_words(&words));
            }
            None => {
                self.drafts.insert(thread.to_owned(), words);
            }
        }
    }

    /// The names of the keys a thread's message already holds.
    fn saved_names(&self, thread: &str) -> Vec<String> {
        let words = self.words_of(thread);
        let saved = pasted::references(&words);
        saved.into_iter().map(|one| one.name.to_owned()).collect()
    }

    /// The keys that wait at a thread, each with whether an earlier one has its name.
    fn keys_of(&self, thread: &str) -> Vec<(&Key, bool)> {
        let mut names = self.saved_names(thread);
        let mut keys = Vec::new();
        for key in self.pasted.keys.iter().filter(|key| key.thread == thread) {
            keys.push((key, names.contains(&key.name)));
            names.push(key.name.clone());
        }
        keys
    }

    /// Those of the open thread.
    pub(crate) fn pasted_keys(&self) -> Vec<(&Key, bool)> {
        match self.thread_id() {
            Some(thread) if !self.pasted.keys.is_empty() => self.keys_of(thread),
            _ => Vec::new(),
        }
    }

    pub(crate) fn has_keys(&self, thread: &str) -> bool {
        self.pasted.of(thread).next().is_some()
    }

    pub(crate) fn is_saving_keys(&self) -> bool {
        let thread = self.thread_id();
        thread.is_some_and(|thread| self.pasted.saving.contains_key(thread))
    }

    /// Why the message cannot be sent.
    pub(crate) fn keys_block(&self) -> Option<&'static str> {
        let keys = self.pasted_keys();
        if keys.is_empty() {
            None
        } else if keys.iter().any(|(_, duplicate)| *duplicate) {
            Some("Resolve duplicate key names before sending.")
        } else {
            Some("Secure or remove pending keys before sending.")
        }
    }

    pub(crate) fn toggle_key(&mut self, id: u64) {
        self.pasted.open = (self.pasted.open != Some(id)).then_some(id);
        for key in &mut self.pasted.keys {
            key.shown = false;
            key.confirming = false;
            key.rename = TextEdit::new(if key.id == id { &key.name } else { "" });
        }
    }

    pub(crate) fn key_name_field(&mut self, id: u64) -> Option<&mut TextEdit> {
        self.pasted.key(id).map(|key| &mut key.rename)
    }

    /// The new name, if it can be the key's.
    pub(crate) fn new_key_name(&self, id: u64) -> Option<String> {
        let thread = self.thread_id()?;
        let key = self.pasted.of(thread).find(|key| key.id == id)?;
        let name = &key.rename.text;
        let saved = self.saved_names(thread);
        let mut taken: Vec<&str> = saved.iter().map(String::as_str).collect();
        taken.extend(self.pasted.of(thread).map(|key| key.name.as_str()));
        (*name != key.name && pasted::name_problem(name, taken).is_none()).then(|| name.clone())
    }

    pub(crate) fn rename_key(&mut self, id: u64) {
        let name = self.new_key_name(id);
        if let Some((key, name)) = self.pasted.key(id).zip(name) {
            key.name = name;
        }
    }

    pub(crate) fn reveal_key(&mut self, id: u64) {
        if let Some(key) = self.pasted.key(id) {
            key.shown = !key.shown;
        }
    }

    pub(crate) fn confirm_plain_key(&mut self, id: u64, confirming: bool) {
        if let Some(key) = self.pasted.key(id) {
            key.confirming = confirming;
        }
    }

    pub(crate) fn remove_key(&mut self, id: u64) {
        self.pasted.keys.retain(|key| key.id != id);
    }

    /// The user wants it in the message as it is.
    pub(crate) fn paste_plain_key(&mut self, id: u64) {
        let Some(thread) = self.thread_id().map(str::to_owned) else {
            return;
        };
        let Some(key) = self.pasted.of(&thread).find(|key| key.id == id) else {
            return;
        };
        let words = insert(&self.words_of(&thread), &key.line, None);
        self.remove_key(id);
        self.set_words_of(&thread, words);
    }

    /// The one with this name goes: the reference in the message, or the key that waited first.
    pub(crate) fn replace_key(&mut self, id: u64) {
        let Some(thread) = self.thread_id().map(str::to_owned) else {
            return;
        };
        let Some(key) = self.pasted.of(&thread).find(|key| key.id == id) else {
            return;
        };
        let mut words = self.words_of(&thread);
        let saved = pasted::references(&words);
        if let Some(saved) = saved.into_iter().find(|one| one.name == key.name) {
            words.replace_range(saved.range, "");
            self.set_words_of(&thread, words);
            return;
        }
        let first = self.pasted.of(&thread).find(|one| one.name == key.name);
        if let Some(first) = first.map(|one| one.id).filter(|first| *first != id) {
            self.remove_key(first);
        }
    }

    /// "Secure key": the references go to the end of the message.
    pub(crate) fn secure_shown_keys(&mut self) {
        if let Some(thread) = self.thread_id().map(str::to_owned) {
            self.secure_keys(thread, None);
        }
    }

    fn secure_keys(&mut self, thread: String, at: Option<InsertAt>) {
        let keys = self.keys_of(&thread);
        if !self.can_store_keys() || keys.iter().any(|(_, duplicate)| *duplicate) {
            return;
        }
        let ids: Vec<u64> = keys.iter().map(|(key, _)| key.id).collect();
        if let Some(queued) = self.pasted.saving.get_mut(&thread) {
            *queued = Some(at);
        } else if !ids.is_empty() {
            self.pasted.saving.insert(thread.clone(), None);
            self.save_keys(thread, ids, Vec::new(), at);
        }
    }

    /// Saves one after another; `saved` has the files of those that are.
    fn save_keys(
        &mut self,
        thread: String,
        mut left: Vec<u64>,
        mut saved: Vec<(u64, String)>,
        at: Option<InsertAt>,
    ) {
        while !left.is_empty() {
            let id = left.remove(0);
            let Some(key) = self.pasted.key(id) else {
                continue;
            };
            let call = pasted::store(&thread, &key.value);
            self.call(call, move |main, answer| {
                // What the server says of a refusal is not shown: it can hold the key.
                match answer.ok().as_ref().and_then(pasted::stored) {
                    Some(file) => {
                        saved.push((id, file));
                        main.save_keys(thread, left, saved, at);
                    }
                    None => {
                        main.notify(Notice::error(FAILED));
                        main.place_keys(thread, saved, at);
                    }
                }
            });
            return;
        }
        self.place_keys(thread, saved, at);
    }

    /// Writes the references of the saved keys into the message.
    fn place_keys(&mut self, thread: String, saved: Vec<(u64, String)>, at: Option<InsertAt>) {
        let queued = self.pasted.saving.remove(&thread).flatten();
        let names = self.saved_names(&thread);
        let mut text = String::new();
        let mut placed = Vec::new();
        for (id, file) in saved {
            // Not one that was thrown away with its thread, or whose name is in the message now.
            let key = self.pasted.of(&thread).find(|key| key.id == id);
            if let Some(key) = key.filter(|key| !names.contains(&key.name)) {
                text.push_str(&pasted::reference(&key.name, &file));
                text.push(' ');
                placed.push(id);
            }
        }
        if !placed.is_empty() {
            let words = insert(&self.words_of(&thread), &text, at.as_ref());
            self.pasted.keys.retain(|key| !placed.contains(&key.id));
            self.set_words_of(&thread, words);
        }
        if let Some(at) = queued {
            self.secure_keys(thread, at);
        }
    }

    /// `from` is where the key goes, in bytes of the field's text; the caret without it.
    pub(crate) fn open_add_secret(&mut self, from: Option<usize>) {
        self.pasted.attach_menu = None;
        let Some(thread) = self.thread_id().map(str::to_owned) else {
            return;
        };
        let from = from.unwrap_or_else(|| self.draft.range().0);
        let at = InsertAt {
            at: written_before(&self.draft, from).len(),
            words: self.draft_words(),
        };
        let mut taken = self.saved_names(&thread);
        taken.extend(self.pasted.of(&thread).map(|key| key.name.clone()));
        self.pasted.dialog = Some(Dialog {
            thread,
            value: TextEdit::new(""),
            name: TextEdit::new(""),
            auto: String::new(),
            taken,
            at,
        });
    }

    pub(crate) fn close_add_secret(&mut self) {
        self.pasted.dialog = None;
    }

    /// The dialog, while its thread is the open one.
    pub(crate) fn add_secret_dialog(&self) -> Option<&Dialog> {
        let dialog = self.pasted.dialog.as_ref()?;
        (self.thread_id() == Some(dialog.thread.as_str())).then_some(dialog)
    }

    /// The name follows the value until one is typed.
    pub(crate) fn secret_value_changed(&mut self) {
        let Some(dialog) = &mut self.pasted.dialog else {
            return;
        };
        if dialog.name.text == dialog.auto {
            let found = pasted::detect(&dialog.value.text);
            let name = found.map(|secret| secret.name).unwrap_or_default();
            if name != dialog.auto {
                dialog.name = TextEdit::new(&name);
                dialog.auto = name;
            }
        }
    }

    /// "Add to message": the key is saved at once, with any that wait.
    pub(crate) fn add_secret(&mut self) {
        if !self.add_secret_dialog().is_some_and(Dialog::can_add) {
            return;
        }
        let Some(dialog) = self.pasted.dialog.take() else {
            return;
        };
        // A pasted `NAME=value` line saves only the key.
        let typed = dialog.value.text.trim();
        let value = pasted::detect(typed).map_or_else(|| typed.to_owned(), |secret| secret.value);
        let name = dialog.name.text.clone();
        self.pasted
            .add(&dialog.thread, name, value.clone(), value);
        self.secure_keys(dialog.thread, Some(dialog.at));
    }

    /// The thread is thrown away.
    pub(crate) fn forget_keys(&mut self, thread: &str) {
        self.pasted.keys.retain(|key| key.thread != thread);
    }
}

/// `text` put into a message: at the place it was asked for while the message is as it was, else
/// at the end. A space parts it from a word before it.
fn insert(words: &str, text: &str, at: Option<&InsertAt>) -> String {
    let at = at.filter(|at| at.words == words);
    let at = at.map_or(words.len(), |at| at.at);
    let (before, after) = words.split_at(at);
    let joined = before.chars().next_back().is_none_or(char::is_whitespace);
    let space = if joined { "" } else { " " };
    format!("{before}{space}{text}{after}")
}
