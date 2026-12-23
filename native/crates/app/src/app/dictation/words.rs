//! The two dictionaries of Settings → Voice: the words of this device, and those everyone uses who
//! dictates on the server or in one of its projects (the web app's `speechProjectCustomWords`).

use rune::TextEdit;
use talia_native_client::connection::State as Connection;
use talia_native_client::dictation::vocabulary::{Word, added, aliased};
use talia_native_client::{preferences, settings};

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
        self.change_settings_then(settings::patch(SHARED, value), move |main| {
            let held = &mut main.dictation.shared_held;
            if held.as_ref().is_some_and(|held| held.0 == number) {
                *held = None;
            }
        });
    }
}

impl App {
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
