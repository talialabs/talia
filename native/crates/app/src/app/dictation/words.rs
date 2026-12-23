//! "Your dictionary" on Settings → Voice: the words of this device, and what is being typed for
//! one.

use rune::TextEdit;
use talia_native_client::dictation::vocabulary::{added, aliased};

use crate::app::{App, Main};

impl Main {
    #[must_use]
    pub fn typed_word(&self) -> &TextEdit {
        &self.dictation.word
    }

    pub fn word_field(&mut self) -> &mut TextEdit {
        &mut self.dictation.word
    }

    /// The word another spelling is being typed for, and what is typed.
    #[must_use]
    pub fn typed_alias(&self) -> Option<(&str, &TextEdit)> {
        let alias = self.dictation.alias.as_ref()?;
        Some((alias.0.as_str(), &alias.1))
    }

    pub fn alias_field(&mut self) -> Option<&mut TextEdit> {
        self.dictation.alias.as_mut().map(|alias| &mut alias.1)
    }

    /// Opens the field of another spelling, or closes it.
    pub fn alias_word(&mut self, term: Option<String>) {
        self.dictation.alias = term.map(|term| (term, TextEdit::new("")));
    }

    /// Lets go of what was typed. True when there was anything.
    pub(super) fn wipe_words(&mut self) -> bool {
        let typed = !self.dictation.word.text.is_empty() || self.dictation.alias.is_some();
        self.dictation.word = TextEdit::new("");
        self.dictation.alias = None;
        typed
    }
}

impl App {
    /// "Add" of the dictionary.
    pub fn add_words(&mut self) {
        let Some(main) = self.main_mut() else {
            return;
        };
        let typed = main.dictation.word.text.clone();
        let Some(words) = added(&main.voice_device().words, &typed) else {
            return;
        };
        main.dictation.word = TextEdit::new("");
        self.choose_voice_device(|device| device.words = words);
    }

    /// Enter in the field of another spelling.
    pub fn add_alias(&mut self) {
        let Some(main) = self.main_mut() else {
            return;
        };
        let Some((term, typed)) = &main.dictation.alias else {
            return;
        };
        let Some(words) = aliased(&main.voice_device().words, term, &typed.text) else {
            return;
        };
        main.dictation.alias = None;
        self.choose_voice_device(|device| device.words = words);
    }

    pub fn remove_word(&mut self, term: &str) {
        self.choose_voice_device(|device| device.words.retain(|word| word.term != term));
    }
}
