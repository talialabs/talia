//! Looking through an open file: finding in it, wrapping its lines, copying it: the state, and
//! what changes it.

use std::sync::Arc;

use rune::{TextEdit, WakeKey};
use talia_native_client::file_look::{self, Match, Query};
use talia_native_client::file_tools::{self, Form};
use talia_native_client::time::Millis;

use crate::app::Main;
use crate::app::conversation::Opened;
use crate::app::right::Surface;

/// The wake that takes a "Copied" back.
pub const COPIED: WakeKey = WakeKey::new(71);
/// How long the button says it, as the web app's.
const COPIED_FOR: Millis = 2_000;

#[derive(Default)]
pub struct State {
    /// Long lines run on instead of wrapping. Kept for this run, as the web app's button is.
    pub unwrapped: bool,
    find: Option<Find>,
    copied: Option<(String, Millis)>,
}

/// The find field over a file.
pub struct Find {
    path: String,
    pub input: TextEdit,
    pub query: Query,
    pub found: Arc<[Match]>,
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
    }

    fn at(&self) -> usize {
        let current = self.current.and_then(|one| self.found.get(one));
        current.map_or(0, |one| one.line)
    }
}

impl State {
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
    fn shown_file(&self) -> Option<&str> {
        match self.surface()? {
            Surface::File(path) => Some(path),
            _ => None,
        }
    }

    fn file_lines(&self, path: &str) -> Option<Arc<[String]>> {
        match self.opened_file(path)? {
            Opened::Ready { lines, .. } => Some(Arc::clone(lines)),
            _ => None,
        }
    }

    /// Whether the file at `path` is shown as its lines, not as a picture or rendered.
    #[must_use]
    pub fn shows_lines(&self, path: &str) -> bool {
        match file_tools::form(path) {
            Form::Picture => false,
            Form::Markdown => !self.renders_markdown(path),
            _ => true,
        }
    }

    /// The find field over the file at `path`.
    #[must_use]
    pub fn file_find(&self, path: &str) -> Option<&Find> {
        self.browse
            .file
            .find
            .as_ref()
            .filter(|one| one.path == path)
    }

    /// The find field's text, for the field to change.
    pub fn file_find_mut(&mut self) -> Option<&mut TextEdit> {
        self.browse.file.find.as_mut().map(|one| &mut one.input)
    }

    /// Opens the find field over the file that is shown. False when there is none to look through.
    pub fn open_file_find(&mut self) -> bool {
        let Some(path) = self.shown_file().map(str::to_owned) else {
            return false;
        };
        if !self.shows_lines(&path) || self.file_lines(&path).is_none() {
            return false;
        }
        if self.file_find(&path).is_none() {
            self.browse.file.find = Some(Find {
                path,
                input: TextEdit::new(String::new()),
                query: Query::default(),
                found: Arc::new([]),
                current: None,
            });
        }
        true
    }

    pub fn close_file_find(&mut self) {
        self.browse.file.find = None;
    }

    /// Looks again for what the field and its switches say; the line to bring into sight.
    pub fn file_find_changed(&mut self, flip: impl FnOnce(&mut Query)) -> Option<u32> {
        let find = self.browse.file.find.as_ref()?;
        let lines = self.file_lines(&find.path.clone())?;
        let opened = self.opened_line(&find.path);
        let find = self.browse.file.find.as_mut()?;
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
        let find = self.browse.file.find.as_mut()?;
        find.current = file_look::step(find.current, find.found.len(), back);
        find.line()
    }

    /// The file of `path` has come again: what was found is looked for anew.
    pub(crate) fn file_read_again(&mut self, path: &str) {
        let Some(lines) = self.file_lines(path) else {
            return;
        };
        if let Some(find) = self
            .browse
            .file
            .find
            .as_mut()
            .filter(|one| one.path == path)
        {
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
        match self.opened_file(path)? {
            Opened::Ready {
                text,
                truncated: false,
                ..
            } => Some(Arc::clone(text)),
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
