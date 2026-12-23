//! "Your dictionary" on Settings → Voice: the words of this device, and what is being typed for
//! one.

use rune::TextEdit;
use talia_native_client::dictation::cleanup::{CUE, DEFAULT_INSTRUCTIONS, INSTRUCTIONS, within};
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

    /// Lets go of what was typed. True when there was anything.
    pub(super) fn wipe_words(&mut self) -> bool {
        let typed = !self.dictation.word.text.is_empty() || self.dictation.alias.is_some();
        self.dictation.word = TextEdit::new("");
        self.dictation.alias = None;
        typed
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
