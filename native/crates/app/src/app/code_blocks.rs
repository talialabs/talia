//! What a code block and a table offer: wrap, language, other forms: the state, and what changes it.

use std::collections::HashSet;

use super::Main;

#[derive(Default)]
pub struct State {
    /// The code blocks whose long lines scroll sideways instead of wrapping, by the key of their
    /// text and their place in it. Every other block wraps, as the web app's setting has it at
    /// the start, and like there a choice is not kept past this run.
    unwrapped: HashSet<(String, usize)>,
    /// Moves with every change, so that rows are drawn again.
    version: u64,
}

impl State {
    /// The blocks of the text `doc` that do not wrap, in order.
    #[must_use]
    pub fn unwrapped(&self, doc: &str) -> Vec<usize> {
        let mut blocks: Vec<usize> = { self.unwrapped.iter() }
            .filter(|(of, _)| of == doc)
            .map(|(_, block)| *block)
            .collect();
        blocks.sort_unstable();
        blocks
    }

    #[must_use]
    pub fn version(&self) -> u64 {
        self.version
    }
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
}
