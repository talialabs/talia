//! The keys for threads: next, previous, by number, search: the state, and what changes it.

use talia_native_client::keyboard;
use talia_native_client::shell::{Section, ThreadRow};

use super::Main;

#[derive(Default)]
pub struct State {
    /// The result of the search that Return opens, with the words it was chosen for: other words
    /// start at the top again.
    highlight: Option<(String, String)>,
}

impl Main {
    /// The threads as the sidebar lists them, from the top: what "next" and the numbers go by. A
    /// folded shelf is not among them.
    #[must_use]
    pub fn listed_order(&self) -> Vec<String> {
        let threads = &self.view.shell.threads;
        let open = |section, asked: Option<bool>| {
            asked.unwrap_or_else(|| {
                threads
                    .iter()
                    .any(|row| row.section == section && self.thread_id() == Some(row.id.as_str()))
            })
        };
        let working = open(Section::Working, self.working_open);
        let settled = open(Section::Settled, self.settled_open);
        // The view lists the sections one after the other.
        threads
            .iter()
            .filter(|row| match row.section {
                Section::Active => true,
                Section::Working => working,
                Section::Settled => settled,
            })
            .map(|row| row.id.clone())
            .collect()
    }

    /// The next thread of the list, or the one before.
    pub fn step_thread(&mut self, back: bool) -> bool {
        let order = self.listed_order();
        let to = keyboard::adjacent(&order, self.thread_id(), back).map(str::to_owned);
        to.map(|id| self.open_thread(&id)).is_some()
    }

    /// The thread with this number in the list, counting from 1.
    pub fn jump_thread(&mut self, number: usize) -> bool {
        let to = number
            .checked_sub(1)
            .and_then(|at| self.listed_order().into_iter().nth(at));
        to.map(|id| self.open_thread(&id)).is_some()
    }

    /// The words of the search field, as they are looked for. Empty while nothing is looked for.
    #[must_use]
    pub fn sought(&self) -> String {
        self.search.text.trim().to_lowercase()
    }

    /// The thread of the search's results that Return opens.
    #[must_use]
    pub fn found_thread(&self) -> Option<String> {
        let words = self.sought();
        if words.is_empty() {
            return None;
        }
        let results = self.found(&words);
        match &self.keyboard.highlight {
            Some((of, id)) if *of == words && results.contains(id) => Some(id.clone()),
            _ => results.into_iter().next(),
        }
    }

    fn found(&self, words: &str) -> Vec<String> {
        self.view
            .shell
            .threads
            .iter()
            .filter(|row| matches(row, words))
            .map(|row| row.id.clone())
            .collect()
    }

    /// The arrows in the search field: the next result, or the one before, going round. Returns it.
    pub fn move_found(&mut self, back: bool) -> Option<String> {
        let words = self.sought();
        let results = self.found(&words);
        let at = self.found_thread()?;
        let at = results.iter().position(|id| *id == at)?;
        let step = if back { results.len() - 1 } else { 1 };
        let to = results.get((at + step) % results.len())?.clone();
        self.keyboard.highlight = Some((words, to.clone()));
        Some(to)
    }

    /// Return in the search field: the result is opened and the search is over.
    pub fn open_found(&mut self) -> bool {
        let Some(id) = self.found_thread() else {
            return false;
        };
        self.end_search();
        self.open_thread(&id);
        true
    }

    pub fn end_search(&mut self) {
        self.search.replace_text(String::new());
        self.keyboard.highlight = None;
    }
}

/// Whether the search's words are in a thread's title or its project's name.
#[must_use]
pub fn matches(row: &ThreadRow, words: &str) -> bool {
    row.title.to_lowercase().contains(words) || row.project.to_lowercase().contains(words)
}
