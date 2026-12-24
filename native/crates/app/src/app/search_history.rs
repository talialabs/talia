//! "Recent searches": the words the sidebar's search was used for, which the empty field offers
//! while it has the keyboard (`Sidebar.tsx`, `searchQueryHistoryStore.ts`). One list for the
//! window, as the search is over every server.

use rune::Tx;
use talia_native_client::search_history::remember;

use super::App;
use crate::find_view;

/// What the window holds of the recent searches.
#[derive(Default)]
pub(crate) struct Searches {
    /// The newest first: as the device has them, and where they could not be written, as it
    /// would have them.
    words: Vec<String>,
    /// The last write did not work, so the disk has less than `words`.
    unwritten: bool,
    /// The search field or a button beside it has the keyboard.
    field: bool,
    /// A line of the list, or the button under it, has it.
    list: bool,
    /// The one that is lit: Return puts it into the field.
    chosen: Option<String>,
}

impl Searches {
    pub(crate) fn chosen(&self) -> Option<&str> {
        self.chosen.as_deref()
    }
}

impl App {
    /// The searches that stand in place of the threads: while the empty field, or the list
    /// itself, has the keyboard.
    pub(crate) fn recent_searches(&self) -> Option<&[String]> {
        let main = self.main()?;
        let searches = &self.searches;
        let shown = (searches.field || searches.list)
            && main.thread_query().is_empty()
            && !searches.words.is_empty();
        shown.then_some(&searches.words[..])
    }

    /// The keyboard came to the field and the buttons beside it, or left them.
    pub(crate) fn search_field_focus(&mut self, within: bool) {
        let had = self.searches.field || self.searches.list;
        self.searches.field = within;
        self.searches_focus(had);
    }

    /// The same for the list and its button.
    pub(crate) fn search_list_focus(&mut self, within: bool) {
        let had = self.searches.field || self.searches.list;
        self.searches.list = within;
        self.searches_focus(had);
    }

    fn searches_focus(&mut self, had: bool) {
        let has = self.searches.field || self.searches.list;
        if !has {
            self.searches.chosen = None;
        } else if !had && !self.searches.unwritten {
            // Another window of this app may have searched since.
            self.searches.words = self.store.search_history();
        }
    }

    /// Keeps what the field holds: it has led somewhere, or is being cleared.
    pub(crate) fn remember_search(&mut self) {
        let Some(words) = self.main().map(|main| main.search.text.clone()) else {
            return;
        };
        let next = remember(&self.searches.words, &words);
        let written = self
            .store
            .change_search_history(|kept| remember(&kept, &words));
        self.searches.unwritten = written.is_err();
        self.searches.words = match written {
            Ok(()) => self.store.search_history(),
            Err(_) => next,
        };
    }

    /// "Clear search history".
    pub(crate) fn forget_searches(&mut self) {
        let written = self.store.change_search_history(|_| Vec::new());
        self.searches.unwritten = written.is_err();
        self.searches.words.clear();
        self.searches.chosen = None;
        // The list is gone, and tells nothing when it goes.
        self.searches.list = false;
    }

    /// The cross in the field: the words are kept, the field empties and has the keyboard.
    pub(crate) fn clear_search(&mut self, tx: &mut Tx) {
        self.remember_search();
        if let Some(main) = self.main_mut() {
            main.end_search();
        }
        tx.focus_when_shown(find_view::FIELD, false);
    }

    /// The words are put into the field, and searched for.
    pub(crate) fn search_again(&mut self, words: &str, tx: &mut Tx) {
        self.searches.chosen = None;
        self.searches.list = false;
        if let Some(main) = self.main_mut() {
            main.search.replace_text(words);
            find_view::changed(self, tx);
        }
    }

    pub(crate) fn choose_search(&mut self, words: Option<String>) {
        self.searches.chosen = words;
    }

    /// The arrows in the empty field: the next search, or the one before, going round; with none
    /// lit, the first or the last. Returns its place.
    pub(crate) fn move_search(&mut self, back: bool) -> Option<usize> {
        let words = self.recent_searches()?;
        let count = words.len();
        let chosen = self.searches.chosen();
        let at = chosen.and_then(|chosen| words.iter().position(|one| one == chosen));
        let to = match (at, back) {
            (None, false) => 0,
            (None, true) => count - 1,
            (Some(at), false) => (at + 1) % count,
            (Some(at), true) => (at + count - 1) % count,
        };
        self.searches.chosen = words.get(to).cloned();
        Some(to)
    }
}
