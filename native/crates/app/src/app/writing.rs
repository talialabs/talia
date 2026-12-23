//! What is put into the message field: what a paste puts where, and which pasted text becomes a
//! file of the message.

use talia_native_client::places::files::LARGEST_FILE;
use talia_native_client::send::MOST_PICTURES;
use talia_native_client::writing::{self, Change};

use super::quotes::written_before;
use super::*;

const TOO_LARGE_FILE: &str = "Pasted text is too large to attach. \
    Reduce the clipboard contents or save a smaller excerpt as a file.";

impl Main {
    /// Where byte `at` of the field stands in the written words.
    fn words_offset(&self, at: usize) -> usize {
        written_before(&self.draft, at).len()
    }

    /// Where byte `at` of the written words stands in the field, which has a chip for each link.
    fn field_offset(&self, at: usize) -> usize {
        let mut shorter = 0;
        for (range, link) in self.draft.pills() {
            if range.start + shorter + link.len() > at {
                break;
            }
            shorter += link.len() - range.len();
        }
        at - shorter
    }

    /// Makes a change of the written words in the field, so that undo takes it back.
    fn change_words(&mut self, change: &Change) {
        let (from, to) = (self.field_offset(change.from), self.field_offset(change.to));
        self.draft.set_selection(from, to);
        self.draft.insert(&change.text);
        self.chips_for_links();
        let caret = self.field_offset(change.caret);
        self.draft.set_caret(caret);
    }

    /// Takes pasted text: into the words as the web app's field does, or, when `folds` and it is
    /// long, as a file of the message. False when the field is to paste it as it is.
    pub fn paste_text(&mut self, content: &str, folds: bool) -> bool {
        let text = writing::plain(content);
        // A key waits beside the field, so it is in no draft and no file of the message.
        // "Paste as plain text" asks for it in the words, as in the web app.
        if folds && self.paste_keys(&text) {
            return true;
        }
        // An answer to a question is only text.
        if self.question().is_some() {
            return false;
        }
        if text.is_empty() {
            return false;
        }
        let (start, end) = self.draft.range();
        let (from, to) = (self.words_offset(start), self.words_offset(end));
        let words = self.draft_words();
        let too_long = writing::too_long(&words, from, to, &text);
        if folds && writing::becomes_file(&words, from, to, &text) {
            // A queued message that is edited takes no attachments.
            let room = self.pictures().len() + self.files().len() < MOST_PICTURES;
            if room && self.editing_queued().is_none() && self.thread_id().is_some() {
                if too_long && text.len() as u64 > LARGEST_FILE {
                    self.notice = Some(TOO_LARGE_FILE.to_owned());
                    return true;
                }
                let name = writing::file_name(self.files().iter().map(|file| file.name.as_str()));
                self.attach_file(&name, text.into_bytes());
                return true;
            }
        }
        if too_long {
            let (what, why) = (writing::PASTE_TOO_LARGE, writing::PASTE_TOO_LARGE_WHY);
            self.notice = Some(format!("{what}. {why}"));
            return true;
        }
        let change = writing::paste(&words, from, to, &text);
        if (change.from, change.to) == (from, to) && change.text == content {
            return false;
        }
        self.change_words(&change);
        true
    }

    /// "Paste as plain text": into the words however long it is, never a file.
    pub fn paste_plain(&mut self, content: &str) {
        if !self.paste_text(content, false) {
            self.draft.insert(&writing::plain(content));
            self.chips_for_links();
        }
    }
}
