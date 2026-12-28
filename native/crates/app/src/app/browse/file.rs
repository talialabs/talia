//! Looking through an open file: finding in it, wrapping its lines, copying it: the state, and
//! what changes it.

use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;

use rune::{TextEdit, WakeKey};
use talia_native_client::file_look::{self, Match, Query};
use talia_native_client::file_tools::{self, Form};
use talia_native_client::time::Millis;

use crate::app::Main;
use crate::app::conversation::Opened;
use crate::app::file_tools::whole::Whole;

/// The wake that takes a "Copied" back.
pub const COPIED: WakeKey = WakeKey::new(71);
/// How long the button says it, as the web app's.
const COPIED_FOR: Millis = 2_000;

/// A file, by the thread's folder and its path.
type Key = (String, String);

#[derive(Default)]
pub struct State {
    /// Long lines run on instead of wrapping. Kept for this run, as the web app's button is.
    pub unwrapped: bool,
    /// The find fields, by the file they are over.
    finds: HashMap<Key, Find>,
    copied: Option<(String, Millis)>,
}

/// The find field over a file.
pub struct Find {
    pub input: TextEdit,
    pub query: Query,
    pub found: Arc<[Match]>,
    /// Where each line starts in the text that was looked through.
    starts: Vec<usize>,
    pub current: Option<usize>,
}

impl Find {
    /// The number of the current match's line, from 1.
    fn line(&self) -> Option<u32> {
        let one = self.found.get(self.current?)?;
        u32::try_from(one.line + 1).ok()
    }

    /// Looks again; the current match is the first at or after `from`, a line counted from 0.
    fn search(&mut self, lines: &[String], from: usize) {
        self.found = file_look::matches(lines.iter().map(String::as_str), &self.query).into();
        self.current = file_look::first_from(&self.found, from);
        self.starts.clear();
        let mut at = 0;
        for line in lines {
            self.starts.push(at);
            at += line.len() + 1;
        }
    }

    /// Where the matches stand in the whole text, and which of them is the current one.
    pub fn spans(&self) -> impl Iterator<Item = (Range<usize>, bool)> {
        self.found.iter().enumerate().filter_map(|(number, one)| {
            let start = *self.starts.get(one.line)?;
            let range = start + one.range.start..start + one.range.end;
            Some((range, self.current == Some(number)))
        })
    }

    fn at(&self) -> usize {
        let current = self.current.and_then(|one| self.found.get(one));
        current.map_or(0, |one| one.line)
    }
}

impl State {
    /// The file was closed, and its field with it.
    pub(crate) fn close_find(&mut self, key: &Key) {
        self.finds.remove(key);
    }

    /// Whether the file at `path` was copied a moment ago.
    #[must_use]
    pub fn copied(&self, path: &str) -> bool {
        self.copied.as_ref().is_some_and(|(of, _)| of == path)
    }

    /// Takes back a "Copied" whose time is over. True when there was one.
    pub fn expire(&mut self, now: Millis) -> bool {
        let over = self.copied.as_ref().is_some_and(|(_, until)| *until <= now);
        if over {
            self.copied = None;
        }
        over
    }
}

impl Main {
    /// The lines that are looked through: the editor's, where the file is in it.
    fn file_lines(&self, path: &str) -> Option<Arc<[String]>> {
        self.lines_of(&(self.project_folder()?, path.to_owned()))
    }

    fn lines_of(&self, key: &Key) -> Option<Arc<[String]>> {
        if let Some(editing) = self.file_tools.editing.get(key) {
            return Some(editing.edit.text.split('\n').map(str::to_owned).collect());
        }
        self.all_lines(key)
    }

    /// Whether the file at `path` is shown as its lines, not as a picture or rendered.
    #[must_use]
    pub fn shows_lines(&self, path: &str) -> bool {
        if talia_native_client::pdf::is_pdf(path)
            || file_tools::archive::is_archive(path)
            || file_tools::sqlite::is_sqlite(path)
            || file_tools::font::is_font(path)
            || self.plays_file(path)
        {
            return false;
        }
        match file_tools::form(path) {
            Form::Picture => false,
            Form::Markdown => !self.renders_markdown(path),
            Form::Table => !self.renders_table(path),
            Form::Page => !self.renders_page(path),
            Form::Notebook => !self.renders_notebook(path),
            Form::Text => true,
        }
    }

    /// The find field over the file at `path`.
    #[must_use]
    pub fn file_find(&self, path: &str) -> Option<&Find> {
        let key = (self.project_folder()?, path.to_owned());
        self.browse.file.finds.get(&key)
    }

    fn shown_find(&mut self) -> Option<&mut Find> {
        let key = self.file.clone()?;
        self.browse.file.finds.get_mut(&key)
    }

    /// The text of the find field over a file, for the field to change.
    pub fn file_find_of(&mut self, key: &Key) -> Option<&mut TextEdit> {
        Some(&mut self.browse.file.finds.get_mut(key)?.input)
    }

    pub fn file_find_mut(&mut self) -> Option<&mut TextEdit> {
        Some(&mut self.shown_find()?.input)
    }

    /// Opens the find field over the file that is shown, with what stands in it selected. False
    /// when there is none to look through.
    pub fn open_file_find(&mut self) -> bool {
        let Some(key) = self.file.clone() else {
            return false;
        };
        if !self.shows_lines(&key.1) || self.file_lines(&key.1).is_none() {
            return false;
        }
        let find = self.browse.file.finds.entry(key).or_insert_with(|| Find {
            input: TextEdit::new(String::new()),
            query: Query::default(),
            found: Arc::new([]),
            starts: Vec::new(),
            current: None,
        });
        find.input.set_selection(0, find.input.text.len());
        true
    }

    pub fn close_file_find(&mut self) {
        if let Some(key) = self.file.clone() {
            self.browse.file.close_find(&key);
        }
    }

    /// Looks again for what the field and its switches say; the line to bring into sight.
    pub fn file_find_changed(&mut self, flip: impl FnOnce(&mut Query)) -> Option<u32> {
        let path = self.file.clone()?.1;
        let lines = self.file_lines(&path)?;
        let opened = self.opened_line(&path);
        let find = self.shown_find()?;
        let mut query = find.query.clone();
        query.text.clone_from(&find.input.text);
        flip(&mut query);
        if query == find.query {
            return None;
        }
        // Onward from the match that is lit, or else from the line the file was opened at.
        let from = match find.current {
            Some(_) => find.at(),
            None => opened.map_or(0, |line| line.saturating_sub(1) as usize),
        };
        find.query = query;
        find.search(&lines, from);
        find.line()
    }

    /// The next match, or the one before; its line.
    pub fn step_file_find(&mut self, back: bool) -> Option<u32> {
        let find = self.shown_find()?;
        find.current = file_look::step(find.current, find.found.len(), back);
        find.line()
    }

    /// Selects the current match in the editor and says to scroll to it. False when the file is not
    /// in the editor.
    pub(crate) fn show_match_in_editor(&mut self) -> bool {
        let Some((_, path)) = self.file.clone() else {
            return false;
        };
        let Some(find) = self.file_find(&path) else {
            return false;
        };
        let current = find.spans().find(|(_, current)| *current);
        if self.editing(&path).is_none() {
            return false;
        }
        if let Some((range, _)) = current {
            self.reveal_range(&path, range.start, range.end);
        }
        true
    }

    /// The file has come again, or was typed in: what was found is looked for anew.
    pub(crate) fn file_read_again(&mut self, key: &Key) {
        if !self.browse.file.finds.contains_key(key) {
            return;
        }
        let Some(lines) = self.lines_of(key) else {
            return;
        };
        if let Some(find) = self.browse.file.finds.get_mut(key) {
            let from = find.at();
            find.search(&lines, from);
        }
    }

    pub fn toggle_file_wrap(&mut self) {
        self.browse.file.unwrapped = !self.browse.file.unwrapped;
    }

    /// The whole of the file at `path`, when it is here and whole.
    #[must_use]
    pub fn whole_file(&self, path: &str) -> Option<Arc<str>> {
        // What was typed and is not written yet is what the person sees.
        if let Some(editing) = self.editing(path).filter(|one| one.is_unsaved()) {
            return Some(Arc::from(editing.edit.text.as_str()));
        }
        match self.opened_file(path)? {
            Opened::Ready {
                text,
                truncated: false,
                ..
            } => Some(Arc::clone(text)),
            Opened::Ready { .. } if self.whole_is_fresh(path) => match self.whole_of(path)? {
                Whole::Got { text, .. } => Some(Arc::clone(text)),
                Whole::Failed(_) => None,
            },
            _ => None,
        }
    }

    /// The file was copied; when its button stops saying so.
    pub fn file_copied(&mut self, path: &str, now: Millis) -> Millis {
        let until = now + COPIED_FOR;
        self.browse.file.copied = Some((path.to_owned(), until));
        until
    }
}
