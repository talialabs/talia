//! The keys for threads: next, previous, by number, search: the state, and what changes it.

use talia_native_client::keyboard;
use talia_native_client::shell::{self, Section, ThreadRow};

use super::tidy::working_shelf;
use super::{Main, folders};

#[derive(Default)]
pub struct State {
    /// The result of the search that Return opens, by its row's key, with the words it was
    /// chosen for: other words start at the top again.
    highlight: Option<(String, String)>,
}

impl Main {
    /// The threads as the sidebar lists them, from the top: what "next" and the numbers go by. A
    /// folded shelf is not among them.
    #[must_use]
    pub fn listed_order(&self) -> Vec<String> {
        let threads = &self.view.shell.threads;
        let chosen = |row: &ThreadRow| self.thread_id() == Some(row.id.as_str());
        let open = |section| {
            let holds = threads
                .iter()
                .any(|row| row.section == section && chosen(row));
            self.shelf_open(section, holds)
        };
        let working = open(Section::Working);
        let snoozed = open(Section::Snoozed);
        let settled = open(Section::Settled);
        // The drafts stand above them, and are not listed while a search is.
        let drafts = self.thread_query().is_empty().then(|| self.listed_drafts());
        let drafts = drafts.into_iter().flatten().map(|draft| draft.id);
        let shelved = working_shelf(self);
        let listed = threads.iter().filter(|row| self.in_scope(&row.project_id));
        // Without its Working section the list holds what runs, in an order of its own.
        let (mixed, rest): (Vec<_>, Vec<_>) = listed
            .cloned()
            .partition(|row| !shelved && matches!(row.section, Section::Active | Section::Working));
        // With folders the pinned and running threads are in the folders' order.
        let folded = folders::on(self);
        let top = if folded {
            self.folder_order()
        } else {
            let mixed = shell::without_shelf(mixed);
            mixed.iter().map(|row| row.id.clone()).collect()
        };
        // The view lists the sections one after the other.
        drafts
            .chain(top)
            .chain(
                rest.iter()
                    .filter(|row| match row.section {
                        Section::Active => !folded,
                        // A closed one still shows the open thread.
                        Section::Working => working || chosen(row),
                        Section::Snoozed => snoozed || chosen(row),
                        Section::Settled => settled || chosen(row),
                        Section::Unlisted => false,
                    })
                    .map(|row| row.id.clone()),
            )
            .collect()
    }

    /// The next thread of the list, or the one before.
    pub fn step_thread(&mut self, back: bool) -> bool {
        let order = self.listed_order();
        let to = keyboard::adjacent(&order, self.thread_id(), back).map(str::to_owned);
        to.map(|id| self.open_listed(&id)).is_some()
    }

    /// The thread with this number in the list, counting from 1.
    pub fn jump_thread(&mut self, number: usize) -> bool {
        let to = number
            .checked_sub(1)
            .and_then(|at| self.listed_order().into_iter().nth(at));
        to.map(|id| self.open_listed(&id)).is_some()
    }

    /// The result the arrows chose, with the words it was chosen for.
    pub(super) fn highlight(&self) -> Option<(String, String)> {
        self.keyboard.highlight.clone()
    }

    pub(super) fn set_highlight(&mut self, highlight: Option<(String, String)>) {
        self.keyboard.highlight = highlight;
    }

    pub fn end_search(&mut self) {
        self.search.replace_text(String::new());
        self.keyboard.highlight = None;
        self.search_changed(0);
    }
}
