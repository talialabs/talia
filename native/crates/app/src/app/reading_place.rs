//! Where in each thread the reader was when they left it, so that it opens there again
//! (`rememberTimelinePosition`), and where the lists of issues and of pull requests were left. Kept
//! while the app runs.

use rune::ScrollAnchor;

/// Of so many threads, the ones read last.
const THREADS: usize = 100;
/// The rows at the top of what is in sight, more than one because a row may be gone or have become
/// another meanwhile.
pub(crate) const ROWS: usize = 6;

#[derive(Default)]
pub(crate) struct Readings(Vec<(String, Vec<ScrollAnchor>)>);

impl Readings {
    pub(crate) fn keep(&mut self, thread: String, rows: Vec<ScrollAnchor>) {
        self.forget(&thread);
        if rows.is_empty() {
            return;
        }
        if self.0.len() == THREADS {
            self.0.remove(0);
        }
        self.0.push((thread, rows));
    }

    /// Its end is in sight: it opens there, as any other.
    pub(crate) fn forget(&mut self, thread: &str) {
        self.0.retain(|(one, _)| one != thread);
    }

    pub(crate) fn of(&self, thread: &str) -> Option<&[ScrollAnchor]> {
        let found = self.0.iter().find(|(one, _)| one == thread);
        found.map(|(_, rows)| rows.as_slice())
    }
}
