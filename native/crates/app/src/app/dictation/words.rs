//! The two dictionaries of Settings → Voice: the words of this device, and those everyone uses who
//! dictates on the server or in one of its projects (the web app's `speechProjectCustomWords`).

use rune::TextEdit;
use talia_native_client::connection::State as Connection;
use talia_native_client::dictation::cleanup::{CUE, DEFAULT_INSTRUCTIONS, INSTRUCTIONS, within};
use talia_native_client::dictation::vocabulary::{Word, added, aliased};
use talia_native_client::everywhere::Change;
use talia_native_client::{preferences, settings};

use crate::app::settings::Page;
use crate::app::{App, Main};

/// The server's setting of the shared words; a project can have its own.
pub const SHARED: &str = "speechProjectCustomWords";

/// Which dictionary.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Book {
    Device,
    Shared,
}

/// What stands in a dictionary's field, and the word another spelling is being typed for.
#[derive(Default)]
pub(super) struct Typed {
    word: TextEdit,
    alias: Option<(String, TextEdit)>,
}

impl Main {
    #[must_use]
    pub fn typed_word(&self, book: Book) -> &TextEdit {
        &self.dictation.typed[book as usize].word
    }

    pub fn word_field(&mut self, book: Book) -> &mut TextEdit {
        &mut self.dictation.typed[book as usize].word
    }

    /// The word another spelling is being typed for, and what is typed.
    #[must_use]
    pub fn typed_alias(&self, book: Book) -> Option<(&str, &TextEdit)> {
        let alias = self.dictation.typed[book as usize].alias.as_ref()?;
        Some((alias.0.as_str(), &alias.1))
    }

    pub fn alias_field(&mut self, book: Book) -> Option<&mut TextEdit> {
        let typed = &mut self.dictation.typed[book as usize];
        typed.alias.as_mut().map(|alias| &mut alias.1)
    }

    /// Opens the field of another spelling, or closes it.
    pub fn alias_word(&mut self, book: Book, term: Option<String>) {
        self.dictation.typed[book as usize].alias = term.map(|term| (term, TextEdit::new("")));
    }

    #[must_use]
    pub fn typed_cue(&self) -> &TextEdit {
        &self.dictation.cue
    }

    pub fn cue_field(&mut self) -> &mut TextEdit {
        &mut self.dictation.cue
    }

    #[must_use]
    pub fn typed_instructions(&self) -> &TextEdit {
        &self.dictation.instructions
    }

    pub fn instructions_field(&mut self) -> &mut TextEdit {
        &mut self.dictation.instructions
    }

    /// The fields of cleanup show what is kept.
    pub(super) fn show_cleanup(&mut self) {
        let state = &mut self.dictation;
        if state.cue.text != state.device.cue {
            state.cue = TextEdit::new(state.device.cue.clone());
        }
        if state.instructions.text != state.device.instructions {
            state.instructions = TextEdit::new(state.device.instructions.clone());
        }
    }

    /// Whether something is typed on the open page Voice that is not kept: the cue and the
    /// instructions are, with every letter.
    pub(crate) fn has_typed_voice(&self) -> bool {
        let state = &self.dictation;
        let words =
            { state.typed.iter() }.any(|one| !one.word.text.is_empty() || one.alias.is_some());
        self.own_settings_page() == Some(Page::Voice) && (words || state.key_form.is_some())
    }

    /// Lets go of what was typed. True when there was anything.
    pub(super) fn wipe_words(&mut self) -> bool {
        let typed = std::mem::take(&mut self.dictation.typed);
        typed
            .iter()
            .any(|one| !one.word.text.is_empty() || one.alias.is_some())
    }

    /// What was typed for the shared words belongs to the scope it was typed in.
    pub(crate) fn wipe_shared_words(&mut self) {
        self.dictation.typed[Book::Shared as usize] = Typed::default();
    }

    /// The shared words as the server's settings have them. None while those are not read, or
    /// where an entry has a shape this app does not know: the list is everybody's and is sent
    /// whole, so nothing may be built on one that was not read.
    #[must_use]
    pub fn shared_words(&self) -> Option<Vec<Word>> {
        serde_json::from_value(self.value_of(SHARED)?).ok()
    }

    /// Whether the dictionary can be changed now: the shared one lives on the server.
    #[must_use]
    pub fn can_change_words(&self, book: Book) -> bool {
        book == Book::Device
            || matches!(self.view.connection, Connection::Connected { .. })
                && self.shared_words().is_some()
    }

    /// The words of a dictionary. The shared ones are the project's in a project's settings, where
    /// it has its own, else the server's.
    #[must_use]
    pub fn dictionary_words(&self, book: Book) -> Vec<Word> {
        if book == Book::Device {
            return self.voice_device().words.clone();
        }
        // A change of the server's own list counts before the server has answered, also for a
        // project that has none of its own.
        let settings = self.held_settings();
        let own = self
            .settings_scope()
            .is_some_and(|project| preferences::overridden(&settings, project, SHARED));
        if let Some((_, words)) = self.dictation.shared_held.as_ref().filter(|_| !own) {
            return words.clone();
        }
        self.shared_words().unwrap_or_default()
    }

    /// Sends the shared words for the scope of the page; the list is sent whole.
    fn keep_shared_words(&mut self, words: Vec<Word>) {
        let Ok(value) = serde_json::to_value(&words) else {
            return;
        };
        if self.settings_scope().is_some() {
            self.change_scoped(SHARED, value);
            return;
        }
        self.dictation.shared_sends += 1;
        let number = self.dictation.shared_sends;
        self.dictation.shared_held = Some((number, words));
        let payload = settings::patch(SHARED, value);
        self.share_for_all(Change::Patch(payload.clone()));
        self.change_settings_then(payload, move |main| {
            let held = &mut main.dictation.shared_held;
            if held.as_ref().is_some_and(|held| held.0 == number) {
                *held = None;
            }
        });
    }
}

/// A field takes no letter past `most` (UTF-16 units, as a browser counts): what went over is
/// taken out again where it was typed.
fn limit(edit: &mut TextEdit, most: usize) -> String {
    let text = edit.text.to_string();
    let mut over = text.encode_utf16().count().saturating_sub(most);
    if over > 0 {
        let (_, end) = edit.range();
        let mut from = end;
        for (at, letter) in text[..end].char_indices().rev() {
            if over == 0 {
                break;
            }
            over = over.saturating_sub(letter.len_utf16());
            from = at;
        }
        edit.set_selection(from, end);
        edit.insert("");
    }
    within(&edit.text.to_string(), most)
}

impl App {
    /// Keeps the cue as typed, as far as the server takes one.
    pub fn keep_cue(&mut self) {
        let Some(main) = self.main_mut() else {
            return;
        };
        let cue = limit(&mut main.dictation.cue, CUE);
        self.choose_voice_device(|device| device.cue = cue);
    }

    /// The same for one's own instructions.
    pub fn keep_instructions(&mut self) {
        let Some(main) = self.main_mut() else {
            return;
        };
        let typed = limit(&mut main.dictation.instructions, INSTRUCTIONS);
        self.choose_voice_device(|device| device.instructions = typed);
    }

    /// "Built-in" or "Custom"; custom ones start from the built-in text.
    pub fn choose_instructions(&mut self, own: bool) {
        self.choose_voice_device(|device| {
            device.own_instructions = own;
            if own && device.instructions.trim().is_empty() {
                DEFAULT_INSTRUCTIONS.clone_into(&mut device.instructions);
            }
        });
        if let Some(main) = self.main_mut() {
            main.show_cleanup();
        }
    }

    fn keep_words(&mut self, book: Book, words: Vec<Word>) {
        match book {
            Book::Device => self.choose_voice_device(|device| device.words = words),
            Book::Shared => {
                if let Some(main) = self.main_mut() {
                    main.keep_shared_words(words);
                }
            }
        }
    }

    /// "Add" of a dictionary.
    pub fn add_words(&mut self, book: Book) {
        let Some(main) = self.main_mut().filter(|main| main.can_change_words(book)) else {
            return;
        };
        let typed = main.typed_word(book).text.clone();
        let Some(words) = added(&main.dictionary_words(book), &typed) else {
            return;
        };
        *main.word_field(book) = TextEdit::new("");
        self.keep_words(book, words);
    }

    /// Enter in the field of another spelling.
    pub fn add_alias(&mut self, book: Book) {
        let Some(main) = self.main_mut().filter(|main| main.can_change_words(book)) else {
            return;
        };
        let Some((term, typed)) = main.typed_alias(book) else {
            return;
        };
        let Some(words) = aliased(&main.dictionary_words(book), term, &typed.text) else {
            return;
        };
        main.alias_word(book, None);
        self.keep_words(book, words);
    }

    pub fn remove_word(&mut self, book: Book, term: &str) {
        let Some(main) = self.main_mut().filter(|main| main.can_change_words(book)) else {
            return;
        };
        let mut words = main.dictionary_words(book);
        words.retain(|word| word.term != term);
        self.keep_words(book, words);
    }
}
