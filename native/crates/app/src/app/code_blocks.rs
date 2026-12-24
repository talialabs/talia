//! What a code block and a table offer: wrap, language, other forms: the state, and what changes it.

use std::collections::{HashMap, HashSet};

use talia_native_client::time::Millis;

use super::Main;

/// How long a table's button says "Copied", as the web app's.
const COPIED_FOR: Millis = 1_200;

#[derive(Default)]
pub struct State {
    /// The code blocks whose switch was pressed, by the key of their text and their place in it:
    /// whether they wrap. It is not kept past this run, as in the web app.
    switched: HashMap<(String, usize), bool>,
    /// The setting "Word wrap" is off: blocks do not wrap until their switch says so.
    run_on: bool,
    /// The diagrams that show their source instead, by the same.
    sources: HashSet<(String, usize)>,
    /// The diagram that is shown large: its source.
    large: Option<String>,
    /// The table whose copy menu is open: the key of its button, and its source.
    menu: Option<(String, String)>,
    /// The table being drawn to be copied as a picture: its source.
    picture: Option<String>,
    /// The table that was copied a moment ago, and until when its button says so.
    copied: Option<(String, Millis)>,
    /// The rows whose error shows all it came with.
    errors: HashSet<String>,
    /// Moves with every change, so that rows are drawn again.
    version: u64,
}

impl State {
    /// Whether blocks wrap whose switch was not pressed.
    #[must_use]
    pub fn wraps_by_default(&self) -> bool {
        !self.run_on
    }

    /// The blocks of the text `doc` whose switch says other than the setting, in order.
    #[must_use]
    pub fn switched(&self, doc: &str) -> Vec<(usize, bool)> {
        let mut blocks: Vec<(usize, bool)> = { self.switched.iter() }
            .filter(|((of, _), _)| of == doc)
            .map(|((_, block), wraps)| (*block, *wraps))
            .collect();
        blocks.sort_unstable();
        blocks
    }

    #[must_use]
    pub fn large(&self) -> Option<&str> {
        self.large.as_deref()
    }

    #[must_use]
    pub fn picture(&self) -> Option<&str> {
        self.picture.as_deref()
    }

    /// The diagrams of the text `doc` that show their source, in order.
    #[must_use]
    pub fn sources(&self, doc: &str) -> Vec<usize> {
        blocks_of(&self.sources, doc)
    }

    /// The open menu: the key of the table's button and the table's source.
    #[must_use]
    pub fn table_menu(&self) -> Option<(&str, &str)> {
        let (key, source) = self.menu.as_ref()?;
        Some((key, source))
    }

    /// Whether the button keyed `key` still says that what it copies was copied.
    #[must_use]
    pub fn copied(&self, key: &str) -> bool {
        self.copied.as_ref().is_some_and(|(of, _)| of == key)
    }

    /// Whether the row keyed `key` shows all its error came with.
    #[must_use]
    pub fn shows_error(&self, key: &str) -> bool {
        self.errors.contains(key)
    }

    /// Takes back a "Copied" whose time is over. True when there was one.
    pub fn expire(&mut self, now: Millis) -> bool {
        let over = self.copied.as_ref().is_some_and(|(_, until)| *until <= now);
        if over {
            self.copied = None;
            self.version += 1;
        }
        over
    }

    #[must_use]
    pub fn version(&self) -> u64 {
        self.version
    }
}

fn blocks_of(set: &HashSet<(String, usize)>, doc: &str) -> Vec<usize> {
    let mut blocks: Vec<usize> = { set.iter() }
        .filter(|(of, _)| of == doc)
        .map(|(_, block)| *block)
        .collect();
    blocks.sort_unstable();
    blocks
}

impl Main {
    /// Wraps the lines of a code block, or lets them run on.
    pub fn toggle_code_wrap(&mut self, doc: &str, block: usize) {
        let default = self.code_blocks.wraps_by_default();
        let wraps = (self.code_blocks.switched)
            .entry((doc.to_owned(), block))
            .or_insert(default);
        *wraps = !*wraps;
        self.code_blocks.version += 1;
    }

    /// The setting "Word wrap" is now `on`, for code blocks, the diff panel and files.
    pub fn apply_word_wrap(&mut self, on: bool) {
        self.code_blocks.run_on = !on;
        self.code_blocks.version += 1;
        self.browse.file.unwrapped = !on;
        if self.changes.unwrapped == on {
            self.toggle_wrap();
            self.every_pane(Self::follow_pull_settings);
        }
    }

    /// Shows a diagram large, or closes it.
    pub fn set_large_diagram(&mut self, source: Option<String>) {
        self.code_blocks.large = source;
    }

    /// Draws a table aside, to take a picture of it; none when that is done.
    pub fn set_table_picture(&mut self, source: Option<String>) {
        self.code_blocks.picture = source;
    }

    /// Shows the source of a diagram, or the diagram again.
    pub fn toggle_diagram_source(&mut self, doc: &str, block: usize) {
        let entry = (doc.to_owned(), block);
        if !self.code_blocks.sources.remove(&entry) {
            self.code_blocks.sources.insert(entry);
        }
        self.code_blocks.version += 1;
    }

    /// Shows all an error came with, or only its sentence again.
    pub fn toggle_error_details(&mut self, key: &str) {
        if !self.code_blocks.errors.remove(key) {
            self.code_blocks.errors.insert(key.to_owned());
        }
        self.code_blocks.version += 1;
    }

    pub fn open_table_menu(&mut self, key: &str, source: &str) {
        self.code_blocks.menu = Some((key.to_owned(), source.to_owned()));
        self.code_blocks.version += 1;
    }

    pub fn close_table_menu(&mut self) {
        if self.code_blocks.menu.take().is_some() {
            self.code_blocks.version += 1;
        }
    }

    /// The table of the button keyed `key` went to the clipboard at `now`. When its button stops
    /// saying so.
    pub fn table_copied(&mut self, key: &str, now: Millis) -> Millis {
        let until = now + COPIED_FOR;
        self.code_blocks.copied = Some((key.to_owned(), until));
        self.code_blocks.version += 1;
        until
    }
}
