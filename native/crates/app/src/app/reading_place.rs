//! Where in each thread the reader was when they left it, so that it opens there again
//! (`rememberTimelinePosition`), and where the lists of issues and of pull requests were left. Kept
//! while the app runs.

use std::collections::HashMap;

use rune::ScrollAnchor;

/// Of so many threads, the ones read last.
const THREADS: usize = 100;
/// The rows at the top of what is in sight, more than one because a row may be gone or have become
/// another meanwhile.
pub(crate) const ROWS: usize = 6;

#[derive(Default)]
pub(crate) struct Readings {
    left: Vec<(String, Vec<ScrollAnchor>)>,
    /// How often a list became another one, which is read from its top.
    begun: HashMap<&'static str, u64>,
}

impl Readings {
    pub(crate) fn keep(&mut self, thread: String, rows: Vec<ScrollAnchor>) {
        self.forget(&thread);
        if rows.is_empty() {
            return;
        }
        if self.left.len() == THREADS {
            self.left.remove(0);
        }
        self.left.push((thread, rows));
    }

    /// Its end is in sight: it opens there, as any other.
    pub(crate) fn forget(&mut self, thread: &str) {
        self.left.retain(|(one, _)| one != thread);
    }

    /// This list is another one from here on: with another filter, order or search.
    pub(crate) fn begin(&mut self, list: &'static str) {
        self.forget(list);
        *self.begun.entry(list).or_default() += 1;
    }

    pub(crate) fn begun(&self, list: &str) -> u64 {
        self.begun.get(list).copied().unwrap_or_default()
    }

    pub(crate) fn of(&self, thread: &str) -> Option<&[ScrollAnchor]> {
        let found = self.left.iter().find(|(one, _)| one == thread);
        found.map(|(_, rows)| rows.as_slice())
    }
}
