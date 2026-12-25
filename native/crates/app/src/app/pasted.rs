//! Keys that were pasted into a message field, or typed into "Add a secret". They wait here,
//! beside the field and never in it: what is in the field is written to disk. Securing one saves
//! it on the server and puts its reference into the message.
//!
//! The keys are of a field: a thread's message, that of a side chat or subagent beside its
//! thread, or the answer to a question in the pill. They are not of a pane: whichever pane shows
//! the field shows them.

use std::collections::HashMap;
use std::ops::Range;

use rune::TextEdit;
use talia_native_client::pasted::{self, NameProblem};
use talia_native_client::{quotes, writing};

use super::quotes::{chip, links_to_chips, written, written_before};
use super::writing::field_offset;
use super::{Main, PaneId};
use crate::app::notices::Notice;

const FAILED: &str = "Could not secure all keys. Try again.";

/// The field a key was pasted into.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct Place {
    thread: String,
    /// The field of the side chat's pane, not the thread's message.
    side: bool,
    /// The field of the answer to this request of the thread.
    request: Option<String>,
}

impl Place {
    pub(crate) fn side(thread: &str) -> Self {
        Self {
            thread: thread.to_owned(),
            side: true,
            request: None,
        }
    }

    pub(crate) fn message(thread: &str) -> Self {
        Self {
            thread: thread.to_owned(),
            side: false,
            request: None,
        }
    }

    pub(crate) fn answer(thread: &str, request: &str) -> Self {
        Self {
            request: Some(request.to_owned()),
            ..Self::message(thread)
        }
    }
}

/// A key that waits. Never printed: it has no `Debug`.
pub struct Key {
    pub(crate) id: u64,
    of: Place,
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
    /// The fields whose keys are being saved. With each, where a key added meanwhile is to go.
    saving: HashMap<Place, Option<Option<InsertAt>>>,
}

impl State {
    fn key(&mut self, id: u64) -> Option<&mut Key> {
        self.keys.iter_mut().find(|key| key.id == id)
    }

    fn add(&mut self, of: &Place, name: String, value: String, line: String) {
        self.last += 1;
        self.keys.push(Key {
            id: self.last,
            of: of.clone(),
            rename: TextEdit::new(""),
            value,
            line,
            name,
            shown: false,
            confirming: false,
        });
    }

    fn of<'a>(&'a self, place: &'a Place) -> impl Iterator<Item = &'a Key> {
        self.keys.iter().filter(move |key| key.of == *place)
    }

    /// Nothing is left open or in the clear.
    fn hide(&mut self) {
        self.open = None;
        for key in &mut self.keys {
            key.shown = false;
            key.confirming = false;
        }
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

    /// Takes the keys out of a paste into the message. False where there is none, and the field
    /// pastes as ever.
    pub(crate) fn paste_keys(&mut self, text: &str) -> bool {
        let Some(place) = self.thread_id().map(Place::message) else {
            return false;
        };
        let Some(rest) = self.take_keys(&place, text) else {
            return false;
        };
        let (from, to) = self.draft.range();
        if !rest.is_empty() || from != to {
            self.draft.insert(&rest);
            self.chips_for_links();
        }
        true
    }

    /// The field of the question in the pill.
    pub(crate) fn answer_place(&self) -> Option<Place> {
        let ask = self.ask()?;
        Some(Place::answer(&ask.thread, self.asking.as_deref()?))
    }

    /// The same for the answer to the question in the pill.
    pub(crate) fn paste_answer_keys(&mut self, content: &str) -> bool {
        let Some(place) = self.answer_place() else {
            return false;
        };
        let Some(rest) = self.take_keys(&place, &writing::plain(content)) else {
            return false;
        };
        let (from, to) = self.answer_field.range();
        if !rest.is_empty() || from != to {
            self.answer_field.insert(&rest);
        }
        self.write_own();
        true
    }

    /// The question is no longer asked: the keys that waited with its answer wait with the message
    /// of `thread`, where what was typed for it goes.
    pub(super) fn keys_to_message(&mut self, request: &str, thread: &str) {
        for key in &mut self.pasted.keys {
            if key.of.request.as_deref() == Some(request) {
                key.of = Place::message(thread);
            }
        }
    }

    /// The pane whose field has this request's answer, or else one that knows of it: every pane
    /// does.
    fn pane_answering(&self, request: &str) -> Option<PaneId> {
        let find = |is: &dyn Fn(&Self) -> bool| {
            let mut panes = self.panes().into_iter();
            panes.find(|pane| self.with_pane(*pane, is) == Some(true))
        };
        find(&|main| main.is_asking(request)).or_else(|| find(&|main| main.knows_ask(request)))
    }

    /// The same for the field of a side chat or a subagent.
    pub(crate) fn paste_side_keys(&mut self, thread: &str, content: &str) -> bool {
        let place = Place::side(thread);
        let Some(rest) = self.take_keys(&place, &writing::plain(content)) else {
            return false;
        };
        if let Some(field) = self.side_field(thread) {
            let (from, to) = field.range();
            if !rest.is_empty() || from != to {
                field.insert(&rest);
                links_to_chips(field);
            }
        }
        true
    }

    /// The same, for words that the links of the clipboard's HTML were written into: the side
    /// field must not paste what the clipboard says instead.
    pub(crate) fn paste_side_linked(&mut self, thread: &str, text: &str) {
        let shown = super::quotes::foreign(text);
        let text = shown.as_deref().unwrap_or(text);
        if !self.paste_side_keys(thread, text)
            && let Some(field) = self.side_field(thread)
        {
            field.insert(text);
            links_to_chips(field);
        }
    }

    /// "Paste as plain text" in the side field.
    pub(crate) fn paste_side_plain(&mut self, thread: &str, content: &str) {
        let shown = super::quotes::foreign(content);
        let text = writing::plain(shown.as_deref().unwrap_or(content));
        if let Some(field) = self.side_field(thread)
            && !text.is_empty()
        {
            field.insert(&text);
            links_to_chips(field);
        }
    }

    /// The keys of a paste wait at `place`; what else was pasted is returned.
    fn take_keys(&mut self, place: &Place, text: &str) -> Option<String> {
        if !self.holds_keys() {
            return None;
        }
        let paste = pasted::detect_lines(text, |_| false)?;
        for line in paste.lines {
            let secret = line.secret;
            self.pasted.add(place, secret.name, secret.value, line.text);
        }
        Some(paste.rest)
    }

    /// What a field says, wherever it is kept.
    fn words_of(&self, place: &Place) -> String {
        if place.side {
            let chat = self.side_chat(&place.thread);
            return chat.map(|chat| written(&chat.field)).unwrap_or_default();
        }
        if let Some(request) = &place.request {
            let words = |main: &Self| main.answer_words(request);
            return { self.pane_answering(request) }
                .and_then(|pane| self.with_pane(pane, words))
                .unwrap_or_default();
        }
        match self.pane_of(&place.thread) {
            Some(pane) => self.with_pane(pane, Self::draft_words),
            None => self.drafts.get(&place.thread).cloned(),
        }
        .unwrap_or_default()
    }

    /// Puts `text` for the bytes `range` of a field's words. In a field that is there this is an
    /// edit: the caret stays with its words, and undo still works.
    fn splice(&mut self, place: &Place, range: Range<usize>, text: &str) {
        if let Some(request) = &place.request {
            if let Some(pane) = self.pane_answering(request) {
                self.in_pane(pane, |main| main.splice_answer(request, range, text));
            }
            return;
        }
        let edit = |field: &mut TextEdit| splice(field, range.clone(), text);
        if place.side {
            if let Some(field) = self.side_field(&place.thread) {
                edit(field);
            }
        } else if let Some(pane) = self.pane_of(&place.thread) {
            self.in_pane(pane, |main| edit(&mut main.draft));
        } else {
            let mut words = self.words_of(place);
            words.replace_range(range, text);
            self.drafts.insert(place.thread.clone(), words);
        }
    }

    /// The names of the keys a field already holds.
    fn saved_names(&self, place: &Place) -> Vec<String> {
        let words = self.words_of(place);
        let saved = pasted::references(&words);
        saved.into_iter().map(|one| one.name.to_owned()).collect()
    }

    /// The keys that wait at a field, each with whether an earlier one has its name.
    pub(crate) fn keys_at(&self, place: &Place) -> Vec<(&Key, bool)> {
        if self.pasted.of(place).next().is_none() {
            return Vec::new();
        }
        let mut names = self.saved_names(place);
        let mut keys = Vec::new();
        for key in self.pasted.keys.iter().filter(|key| key.of == *place) {
            keys.push((key, names.contains(&key.name)));
            names.push(key.name.clone());
        }
        keys
    }

    pub(crate) fn has_keys(&self, thread: &str) -> bool {
        self.pasted.of(&Place::message(thread)).next().is_some()
    }

    pub(crate) fn has_side_keys(&self, thread: &str) -> bool {
        self.pasted.of(&Place::side(thread)).next().is_some()
    }

    pub(crate) fn is_saving_keys(&self) -> bool {
        let thread = self.thread_id();
        thread.is_some_and(|thread| self.is_saving_at(&Place::message(thread)))
    }

    pub(crate) fn is_saving_at(&self, place: &Place) -> bool {
        self.pasted.saving.contains_key(place)
    }

    /// Why the message cannot be sent.
    pub(crate) fn keys_block(&self) -> Option<&'static str> {
        let thread = self.thread_id()?;
        self.keys_block_at(&Place::message(thread))
    }

    /// Why what is in a field cannot go.
    pub(crate) fn keys_block_at(&self, place: &Place) -> Option<&'static str> {
        let keys = self.keys_at(place);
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

    /// Closes a key's card and hides what was shown.
    pub(crate) fn hide_keys(&mut self) {
        self.pasted.hide();
    }

    /// The thread goes from the screen: "Add a secret" closes with what was typed into it.
    pub(super) fn leave_keys(&mut self, thread: Option<&str>) {
        let dialog = self.pasted.dialog.as_ref();
        if dialog.is_some_and(|dialog| Some(dialog.thread.as_str()) == thread) {
            self.pasted.dialog = None;
        }
        self.hide_keys();
    }

    /// The server was paired with again: the keys that waited still do. No answer comes to a save
    /// that was under way.
    pub(super) fn take_over_keys(&mut self, old: State) {
        self.pasted = old;
        self.pasted.saving.clear();
        self.pasted.dialog = None;
        self.pasted.attach_menu = None;
        self.hide_keys();
    }

    pub(crate) fn key_name_field(&mut self, id: u64) -> Option<&mut TextEdit> {
        self.pasted.key(id).map(|key| &mut key.rename)
    }

    fn key_by_id(&self, id: u64) -> Option<&Key> {
        self.pasted.keys.iter().find(|key| key.id == id)
    }

    /// The new name, if it can be the key's.
    pub(crate) fn new_key_name(&self, id: u64) -> Option<String> {
        let key = self.key_by_id(id)?;
        let name = &key.rename.text;
        let saved = self.saved_names(&key.of);
        let mut taken: Vec<&str> = saved.iter().map(String::as_str).collect();
        taken.extend(self.pasted.of(&key.of).map(|key| key.name.as_str()));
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
        let Some(key) = self.key_by_id(id) else {
            return;
        };
        let (place, line) = (key.of.clone(), key.line.clone());
        let words = self.words_of(&place);
        let (at, text) = placed(&words, &line, None);
        self.remove_key(id);
        self.splice(&place, at..at, &text);
    }

    /// The one with this name goes: the reference in the message, or the key that waited first.
    pub(crate) fn replace_key(&mut self, id: u64) {
        let Some(key) = self.key_by_id(id) else {
            return;
        };
        let (place, name) = (key.of.clone(), key.name.clone());
        let words = self.words_of(&place);
        let saved = pasted::references(&words);
        if let Some(saved) = saved.into_iter().find(|one| one.name == name) {
            self.splice(&place, saved.range, "");
            return;
        }
        let first = self.pasted.of(&place).find(|one| one.name == name);
        if let Some(first) = first.map(|one| one.id).filter(|first| *first != id) {
            self.remove_key(first);
        }
    }

    /// "Secure key": the references go to the end of the field.
    pub(crate) fn secure_keys_at(&mut self, place: &Place) {
        self.secure_keys(place.clone(), None);
    }

    fn secure_keys(&mut self, place: Place, at: Option<InsertAt>) {
        let keys = self.keys_at(&place);
        if !self.can_store_keys() || keys.iter().any(|(_, duplicate)| *duplicate) {
            return;
        }
        let ids: Vec<u64> = keys.iter().map(|(key, _)| key.id).collect();
        if let Some(queued) = self.pasted.saving.get_mut(&place) {
            *queued = Some(at);
        } else if !ids.is_empty() {
            self.pasted.saving.insert(place.clone(), None);
            self.save_keys(place, ids, Vec::new(), at);
        }
    }

    /// Saves one after another; `saved` has the files of those that are.
    fn save_keys(
        &mut self,
        place: Place,
        mut left: Vec<u64>,
        mut saved: Vec<(u64, String)>,
        at: Option<InsertAt>,
    ) {
        while !left.is_empty() {
            let id = left.remove(0);
            let Some(key) = self.pasted.key(id) else {
                continue;
            };
            let call = pasted::store(&place.thread, &key.value);
            self.call(call, move |main, answer| {
                // What the server says of a refusal is not shown: it can hold the key.
                match answer.ok().as_ref().and_then(pasted::stored) {
                    Some(file) => {
                        saved.push((id, file));
                        main.save_keys(place, left, saved, at);
                    }
                    None => {
                        main.notify(Notice::error(FAILED));
                        main.place_keys(place, saved, at);
                    }
                }
            });
            return;
        }
        self.place_keys(place, saved, at);
    }

    /// Writes the references of the saved keys into the field.
    fn place_keys(&mut self, place: Place, saved: Vec<(u64, String)>, at: Option<InsertAt>) {
        let queued = self.pasted.saving.remove(&place).flatten();
        let names = self.saved_names(&place);
        let mut text = String::new();
        let mut placed_ids = Vec::new();
        for (id, file) in saved {
            // Not one that was thrown away with its thread, or whose name is in the field now.
            let key = self.pasted.of(&place).find(|key| key.id == id);
            if let Some(key) = key.filter(|key| !names.contains(&key.name)) {
                text.push_str(&pasted::reference(&key.name, &file));
                text.push(' ');
                placed_ids.push(id);
            }
        }
        if !placed_ids.is_empty() {
            let words = self.words_of(&place);
            let (to, text) = placed(&words, &text, at.as_ref());
            self.pasted.keys.retain(|key| !placed_ids.contains(&key.id));
            self.splice(&place, to..to, &text);
        }
        if let Some(at) = queued {
            self.secure_keys(place, at);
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
        let place = Place::message(&thread);
        let mut taken = self.saved_names(&place);
        taken.extend(self.pasted.of(&place).map(|key| key.name.clone()));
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

    /// Whether "Add a secret" is up with something in it.
    pub(super) fn adds_a_secret(&self) -> bool {
        self.add_secret_dialog()
            .is_some_and(|one| !(one.value.text.is_empty() && one.name.text.is_empty()))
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
        let place = Place::message(&dialog.thread);
        self.pasted.add(&place, name, value.clone(), value);
        self.secure_keys(place, Some(dialog.at));
    }

    /// The thread is thrown away.
    pub(crate) fn forget_keys(&mut self, thread: &str) {
        self.pasted.keys.retain(|key| key.of.thread != thread);
        self.leave_keys(Some(thread));
    }
}

/// Where `text` goes into a field's words, and with what before it: at the place it was asked for
/// while the words are as they were, else at the end. A space parts it from a word before it.
fn placed(words: &str, text: &str, at: Option<&InsertAt>) -> (usize, String) {
    let at = at.filter(|at| at.words == words);
    let at = at.map_or(words.len(), |at| at.at);
    let before = &words[..at];
    let joined = before.chars().next_back().is_none_or(char::is_whitespace);
    let space = if joined { "" } else { " " };
    (at, format!("{space}{text}"))
}

/// [`Main::splice`] in a field, where each saved key's reference is a chip.
fn splice(field: &mut TextEdit, range: Range<usize>, text: &str) {
    let (start, end) = field.range();
    let (from, to) = (
        field_offset(field, range.start),
        field_offset(field, range.end),
    );
    let length = field.text.len();
    field.set_selection(from, to);
    let mut at = 0;
    for (reference, label) in quotes::chips(text) {
        if at < reference.start {
            field.insert(&text[at..reference.start]);
        }
        field.insert_pill(&text[reference.clone()], &chip(&label));
        at = reference.end;
    }
    // With nothing to put there this takes the selection away.
    if at < text.len() || text.is_empty() {
        field.insert(&text[at..]);
    }
    let new_end = (field.text.len() + to).saturating_sub(length);
    let moved = |old: usize| match old {
        old if old < from => old,
        old if old >= to => (old + new_end).saturating_sub(to),
        _ => new_end,
    };
    field.set_selection(moved(start), moved(end));
}
