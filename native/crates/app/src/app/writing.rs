//! What the message field does with plain text as the web app's editor does: what Return does in
//! a list, a quote and code, the language of a code block, what a paste puts where, and which
//! pasted text becomes a file of the message.

use rune::TextEdit;
use talia_native_client::places::files::LARGEST_FILE;
use talia_native_client::send::MOST_PICTURES;
use talia_native_client::writing::{self, Block, Change};

use super::quotes::{in_words, written, written_before};
use super::*;

const TOO_LARGE_FILE: &str = "Pasted text is too large to attach. \
    Reduce the clipboard contents or save a smaller excerpt as a file.";

#[derive(Default)]
pub struct State {
    /// The list of languages, while it is open.
    languages: Option<Languages>,
}

impl State {
    /// The text of the list's search field.
    pub fn search_text(&mut self) -> Option<&mut TextEdit> {
        self.languages.as_mut().map(|open| &mut open.search)
    }
}

/// The languages a code block can be of, under their search field.
pub struct Languages {
    /// The thread whose message it was opened on.
    thread: Option<String>,
    pub search: TextEdit,
    /// What the search said when `marked` was chosen.
    searched: String,
    /// The one Return takes.
    marked: usize,
}

/// One row of the list.
pub struct Language {
    /// The word after the fence.
    pub id: String,
    pub name: String,
    /// The block has it now.
    pub current: bool,
    pub marked: bool,
}

/// Where byte `at` of a field's written words stands in the field, which has a chip for each link.
pub(super) fn field_offset(field: &TextEdit, at: usize) -> usize {
    let mut shorter = 0;
    for (range, link) in field.pills() {
        if range.start + shorter + link.len() > at {
            break;
        }
        shorter += link.len() - range.len();
    }
    at - shorter
}

impl Main {
    /// Where byte `at` of the field stands in the written words.
    fn words_offset(&self, at: usize) -> usize {
        written_before(&self.draft, at).len()
    }

    /// Where byte `at` of the written words stands in the field, which has a chip for each link.
    fn field_offset(&self, at: usize) -> usize {
        field_offset(&self.draft, at)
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

    /// The message that is written for the open thread, or for a side chat, wherever it is while
    /// the field holds an answer to a question.
    pub(crate) fn words_in(&self, side: Option<&str>) -> String {
        let Some(side) = side else {
            return self.message_words();
        };
        let aside = self.side_words_aside(side).map(str::to_owned);
        aside
            .or_else(|| Some(written(&self.side_chat(side)?.field)))
            .unwrap_or_default()
    }

    /// Takes the first `count` bytes of these words away. The caret stays at its character.
    pub(crate) fn cut_before(&mut self, side: Option<&str>, count: usize) {
        let cut = |field: &mut TextEdit| {
            let count = field_offset(field, count);
            let caret = field.range().1;
            field.set_selection(0, count);
            field.insert("");
            field.set_caret(caret.saturating_sub(count));
        };
        match (side, &mut self.asking) {
            (Some(side), _) => self.in_side_words(side, cut),
            (None, Some(asking)) => in_words(&mut asking.kept, cut),
            (None, None) => cut(&mut self.draft),
        }
    }

    /// The message as it is sent: the Markdown the web app writes for these words.
    pub(super) fn message_to_send(&self) -> String {
        writing::as_sent(&self.draft_words()).trim().to_owned()
    }

    /// What is selected, in the written words.
    fn selected_words(&self) -> (usize, usize) {
        let (start, end) = self.draft.range();
        (self.words_offset(start), self.words_offset(end))
    }

    /// Return in a code block, or behind a fence that was just typed: a line of code, and never
    /// the message sent. False elsewhere.
    pub fn return_in_code(&mut self) -> bool {
        // An answer to a question is only text.
        if self.question().is_some() {
            return false;
        }
        let words = self.draft_words();
        let (from, to) = self.selected_words();
        let block = |at| writing::block_at(&words, at).map(|block| block.start);
        block(from) == block(to) && self.break_with(writing::return_in_code)
    }

    /// A new line in a list or a quote goes on with it, or leaves it from an empty line. False
    /// where a line break is only that.
    pub fn new_list_line(&mut self) -> bool {
        self.question().is_none() && self.break_with(writing::line_break)
    }

    /// Breaks the line where the selection begins, in its place, if `how` has something to say.
    fn break_with(&mut self, how: fn(&str, usize) -> Option<Change>) -> bool {
        let words = self.draft_words();
        let (from, to) = self.selected_words();
        let without = format!("{}{}", &words[..from], &words[to..]);
        let Some(change) = how(&without, from) else {
            return false;
        };
        if from < to {
            self.change_words(&Change {
                from,
                to,
                text: String::new(),
                caret: from,
            });
        }
        self.change_words(&change);
        true
    }

    /// The code block the caret is in, with the written words.
    fn code_at_caret(&self) -> Option<(String, Block)> {
        if self.question().is_some() {
            return None;
        }
        let words = self.draft_words();
        let block = writing::block_at(&words, self.selected_words().0)?;
        Some((words, block))
    }

    /// The language of the code block the caret is in, as the word after its fence.
    #[must_use]
    pub fn code_language(&self) -> Option<String> {
        let (words, block) = self.code_at_caret()?;
        Some(writing::language_of(block.info(&words)).to_owned())
    }

    /// The list of languages, when it is open.
    #[must_use]
    pub fn languages(&self) -> Option<&Languages> {
        let open = self.writing.languages.as_ref();
        open.filter(|open| open.thread.as_deref() == self.thread_id())
    }

    /// The list opens on the block's own language, as the web app's does.
    pub fn open_languages(&mut self) -> Option<String> {
        let thread = self.thread_id().map(str::to_owned);
        self.writing.languages = Some(Languages {
            thread,
            search: TextEdit::default(),
            searched: String::new(),
            marked: 0,
        });
        let rows = self.language_rows();
        let at = rows.iter().position(|row| row.current)?;
        self.writing.languages.as_mut()?.marked = at;
        rows.get(at).map(|row| row.id.clone())
    }

    pub fn close_languages(&mut self) {
        self.writing.languages = None;
    }

    /// The search field's text or caret changed.
    pub fn searched_languages(&mut self) {
        if let Some(open) = &mut self.writing.languages
            && open.searched != open.search.text
        {
            open.searched = open.search.text.clone();
            open.marked = 0;
        }
    }

    /// The rows of the open list. A language the block has that is not listed stands on top.
    #[must_use]
    pub fn language_rows(&self) -> Vec<Language> {
        let Some((open, word)) = self.languages().zip(self.code_language()) else {
            return Vec::new();
        };
        let listed = writing::language(&word);
        let current = listed.map_or(word.as_str(), |(id, _)| id);
        let query = open.search.text.trim().to_lowercase();
        let unknown = listed.is_none() && !word.is_empty();
        let unknown = unknown && word.to_lowercase().contains(&query);
        let unknown = unknown.then_some((word.as_str(), word.as_str()));
        let found = writing::matching_languages(&query);
        let rows: Vec<(&str, &str)> = unknown.into_iter().chain(found).collect();
        let marked = open.marked.min(rows.len().saturating_sub(1));
        let row = |(index, (id, name)): (usize, (&str, &str))| Language {
            id: id.to_owned(),
            name: name.to_owned(),
            current: id == current,
            marked: index == marked,
        };
        rows.into_iter().enumerate().map(row).collect()
    }

    /// Up or down in the open list, around its ends. Returns the one marked now.
    pub fn move_in_languages(&mut self, up: bool) -> Option<String> {
        let rows = self.language_rows();
        let at = rows.iter().position(|row| row.marked)?;
        let next = if up {
            at.checked_sub(1).unwrap_or(rows.len() - 1)
        } else {
            (at + 1) % rows.len()
        };
        self.writing.languages.as_mut()?.marked = next;
        rows.get(next).map(|row| row.id.clone())
    }

    /// Writes a language after the fence of the block the caret is in, and closes the list.
    pub fn choose_language(&mut self, id: &str) {
        self.close_languages();
        let Some((words, block)) = self.code_at_caret() else {
            return;
        };
        let (from, to) = (block.start + block.fence, block.open_end);
        let text = writing::with_language(block.info(&words), id);
        let caret = self.selected_words().0;
        let caret = if caret >= to {
            caret - (to - from) + text.len()
        } else {
            caret.min(from + text.len())
        };
        self.change_words(&Change {
            from,
            to,
            text,
            caret,
        });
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
                let (held, size) = (self.files().len(), text.len() as u64);
                self.attach_file(&name, text.into_bytes());
                if self.files().len() > held {
                    self.tell_pasted_file(&name, size);
                }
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

    /// That a long paste became a file, and the key that would have kept it in the words.
    fn tell_pasted_file(&mut self, name: &str, size: u64) {
        let keys = if cfg!(target_os = "macos") {
            "\u{2318}\u{21e7}V"
        } else {
            "Ctrl+Shift+V"
        };
        let size = talia_native_client::attached::bytes(size);
        let why = format!("Use {keys} to keep a large paste inline. {size}");
        let notice = Notice::info(format!("Large paste attached as {name}"));
        self.notify(notice.text(why).no_copy());
    }

    /// A paste of words that the links of the clipboard's HTML were written into. The field must
    /// not paste what the clipboard says instead.
    pub(crate) fn paste_linked(&mut self, text: &str) {
        let shown = super::quotes::foreign(text);
        let text = shown.as_deref().unwrap_or(text);
        if !self.paste_text(text, true) {
            self.draft.insert(text);
            self.chips_for_links();
        }
    }

    /// "Paste as plain text": into the words however long it is, never a file.
    pub fn paste_plain(&mut self, content: &str) {
        let shown = super::quotes::foreign(content);
        let content = shown.as_deref().unwrap_or(content);
        if !self.paste_text(content, false) {
            self.draft.insert(&writing::plain(content));
            self.chips_for_links();
        }
    }
}
