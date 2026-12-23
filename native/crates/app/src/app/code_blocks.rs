//! What a code block and a table offer: wrap, language, other forms: the state, and what changes it.

use std::collections::HashSet;

use talia_native_client::time::Millis;

use super::Main;

/// How long a table's button says "Copied", as the web app's.
const COPIED_FOR: Millis = 1_200;

#[derive(Default)]
pub struct State {
    /// The code blocks whose long lines scroll sideways instead of wrapping, by the key of their
    /// text and their place in it. Every other block wraps, as the web app's setting has it at
    /// the start, and like there a choice is not kept past this run.
    unwrapped: HashSet<(String, usize)>,
    /// The diagrams that show their source instead, by the same.
    sources: HashSet<(String, usize)>,
    /// The table whose copy menu is open: the key of its button, and its source.
    menu: Option<(String, String)>,
    /// The table that was copied a moment ago, and until when its button says so.
    copied: Option<(String, Millis)>,
    /// Moves with every change, so that rows are drawn again.
    version: u64,
}

impl State {
    /// The blocks of the text `doc` that do not wrap, in order.
    #[must_use]
    pub fn unwrapped(&self, doc: &str) -> Vec<usize> {
        blocks_of(&self.unwrapped, doc)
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

    /// Whether the button keyed `key` still says that its table was copied.
    #[must_use]
    pub fn copied(&self, key: &str) -> bool {
        self.copied.as_ref().is_some_and(|(of, _)| of == key)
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
        let entry = (doc.to_owned(), block);
        if !self.code_blocks.unwrapped.remove(&entry) {
            self.code_blocks.unwrapped.insert(entry);
        }
        self.code_blocks.version += 1;
    }

    /// Shows the source of a diagram, or the diagram again.
    pub fn toggle_diagram_source(&mut self, doc: &str, block: usize) {
        let entry = (doc.to_owned(), block);
        if !self.code_blocks.sources.remove(&entry) {
            self.code_blocks.sources.insert(entry);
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
