//! What is done with a terminal's text: the search in it, the menu of a right click, and "Add to
//! chat" (`ThreadTerminalDrawer.tsx`).

use rune::{PointerPress, TextEdit};
use serde_json::{Value, json};
use talia_native_client::tabs::Direction;
use talia_native_client::terminal::{Match, context};

use super::Id;
use crate::app::Main;
use crate::app::notices::Notice;

/// The longest query (`maxLength` of the web app's field).
const LONGEST_QUERY: usize = 200;

/// The bar that searches a terminal.
pub struct Find {
    pub query: TextEdit,
    matches: Vec<Match>,
    /// The match that is shown.
    active: Option<usize>,
}

impl Find {
    /// What stands beside the field: which match of how many.
    #[must_use]
    pub fn count(&self) -> String {
        if self.query.text.is_empty() {
            return String::new();
        }
        match self.active {
            Some(active) => format!("{}/{}", active + 1, self.matches.len()),
            None => "0/0".to_owned(),
        }
    }

    /// Something is searched for and nothing is found.
    #[must_use]
    pub fn nothing(&self) -> bool {
        !self.query.text.is_empty() && self.matches.is_empty()
    }

    /// There is a match to go to.
    #[must_use]
    pub fn steps(&self) -> bool {
        !self.matches.is_empty()
    }

    fn searched(&self) -> String {
        self.query.text.chars().take(LONGEST_QUERY).collect()
    }
}

/// The menu of a terminal, open at the point that was pressed.
#[derive(Clone)]
pub struct Menu {
    pub(super) id: Id,
    pub at: PointerPress,
    /// What was selected when it opened: "Add to chat" takes that or nothing.
    selected: Option<String>,
}

/// What the entries of the menu can do now.
pub struct Offers {
    pub terminal: String,
    pub at: PointerPress,
    /// Something is selected.
    pub selected: bool,
    /// The message field takes a chip now.
    pub chat: bool,
    pub paste: bool,
}

impl Main {
    #[must_use]
    pub fn terminal_find(&self, terminal: &str) -> Option<&Find> {
        self.terminal.finds.get(&self.term_id(terminal)?)
    }

    /// The field of the search, to be edited.
    pub(crate) fn terminal_query(&mut self, terminal: &str) -> Option<&mut TextEdit> {
        let id = self.term_id(terminal)?;
        self.terminal.finds.get_mut(&id).map(|find| &mut find.query)
    }

    /// Opens the search of a terminal, or selects what its field holds.
    pub fn open_terminal_find(&mut self, terminal: &str) {
        let Some(id) = self.term_id(terminal) else {
            return;
        };
        if !self.terminal.terms.contains_key(&id) {
            return;
        }
        let find = self.terminal.finds.entry(id).or_insert_with(|| Find {
            query: TextEdit::new(""),
            matches: Vec::new(),
            active: None,
        });
        let end = find.query.text.len();
        find.query.set_selection(0, end);
    }

    /// The query was edited: the newest match is shown, the one nearest the prompt.
    pub fn terminal_find_changed(&mut self, terminal: &str) {
        let Some(id) = self.term_id(terminal) else {
            return;
        };
        let (Some(term), Some(find)) = (
            self.terminal.terms.get_mut(&id),
            self.terminal.finds.get_mut(&id),
        ) else {
            return;
        };
        let query = find.searched();
        let had = find.active.is_some();
        find.matches = term.vt.find(&query);
        find.active = find.matches.len().checked_sub(1);
        if let Some(active) = find.active {
            term.vt.reveal(find.matches[active], &query);
        } else if had {
            term.vt.clear_selection();
        }
        term.redraw();
    }

    /// To the next match down, or the one above.
    pub fn terminal_find_step(&mut self, terminal: &str, forward: bool) {
        let Some(id) = self.term_id(terminal) else {
            return;
        };
        let (Some(term), Some(find)) = (
            self.terminal.terms.get_mut(&id),
            self.terminal.finds.get_mut(&id),
        ) else {
            return;
        };
        let query = find.searched();
        if query.is_empty() {
            return;
        }
        // Output since the last step can add or move matches, so it is searched again.
        let current = find.active.map(|active| find.matches[active]);
        find.matches = term.vt.find(&query);
        let total = find.matches.len();
        if total == 0 {
            find.active = None;
            return;
        }
        let at = current.and_then(|current| find.matches.iter().position(|one| *one >= current));
        let after = at.unwrap_or(total);
        let exact = at.is_some_and(|at| Some(find.matches[at]) == current);
        let next = if forward {
            (after + usize::from(exact)) % total
        } else {
            (after + total - 1) % total
        };
        find.active = Some(next);
        term.vt.reveal(find.matches[next], &query);
        term.redraw();
    }

    pub fn close_terminal_find(&mut self, terminal: &str) {
        let Some(id) = self.term_id(terminal) else {
            return;
        };
        let Some(find) = self.terminal.finds.remove(&id) else {
            return;
        };
        // A selected match would turn the next Ctrl+C into a copy.
        if find.active.is_some()
            && let Some(term) = self.terminal.terms.get_mut(&id)
        {
            term.vt.clear_selection();
            term.redraw();
        }
    }

    pub fn open_terminal_menu(&mut self, terminal: &str, at: PointerPress) {
        let Some(id) = self.term_id(terminal) else {
            return;
        };
        let selected = self
            .terminal
            .terms
            .get(&id)
            .and_then(|one| one.vt.selected());
        self.terminal.menu = Some(Menu { id, at, selected });
    }

    pub fn close_terminal_menu(&mut self) {
        self.terminal.menu = None;
    }

    /// The open menu, if its terminal is of the open thread.
    #[must_use]
    pub fn terminal_menu(&self) -> Option<Offers> {
        let menu = self.terminal.menu.as_ref()?;
        if Some(menu.id.0.as_str()) != self.thread_id() {
            return None;
        }
        let term = self.terminal.terms.get(&menu.id)?;
        Some(Offers {
            terminal: menu.id.1.clone(),
            at: menu.at,
            selected: menu.selected.is_some(),
            // A queued message that is edited carries the records it was sent with.
            chat: self.with_pane(self.panel_pane(), |main| main.editing_queued().is_none())
                == Some(true),
            paste: term.opened,
        })
    }

    /// The words a copy takes.
    #[must_use]
    pub fn terminal_selected(&self, terminal: &str) -> Option<String> {
        self.terminal(terminal)?.vt.selected()
    }

    pub fn terminal_select_all(&mut self, terminal: &str) {
        self.with_term(terminal, |term| term.vt.select_all());
    }

    /// "Jump to latest".
    pub fn terminal_to_end(&mut self, terminal: &str) {
        self.with_term(terminal, |term| term.vt.scroll_to_end());
    }

    fn with_term(&mut self, terminal: &str, change: impl FnOnce(&mut super::Term)) {
        let Some(id) = self.term_id(terminal) else {
            return;
        };
        if let Some(term) = self.terminal.terms.get_mut(&id) {
            change(term);
            term.redraw();
        }
    }

    /// Puts the selection into the message field of the thread's conversation as a chip. One that is
    /// not on the screen is shown, beside the terminal when it has no tab
    /// (`addTerminalContextFromChat`). False when it could not.
    pub fn terminal_add_to_chat(&mut self, terminal: &str) -> bool {
        let Some(thread) = self.held().map(|held| held.thread.clone()) else {
            return self.put_selection(terminal);
        };
        if self.pane_of(&thread).is_none() {
            if self.tab_of(&thread).is_some() {
                self.open_thread(&thread);
            } else {
                self.open_beside(&thread, Direction::Left);
            }
        }
        let pane = self.pane_of(&thread);
        let added = pane.and_then(|pane| self.in_pane(pane, |main| main.put_selection(terminal)));
        added == Some(true)
    }

    fn put_selection(&mut self, terminal: &str) -> bool {
        let Some(id) = self.term_id(terminal) else {
            return false;
        };
        let asked = self.terminal.menu.as_ref().filter(|menu| menu.id == id);
        let asked = asked.and_then(|menu| menu.selected.clone());
        let Some(term) = self.terminal.terms.get(&id) else {
            return false;
        };
        // Output can have moved other words under the selection since the menu opened.
        if asked.is_some() && asked != term.vt.selected() {
            return false;
        }
        let Some(selection) = term.vt.selection() else {
            return false;
        };
        if self.editing_queued().is_some() {
            return false;
        }
        if self.asking.is_some() {
            let notice = Notice::info("Terminal output can't be added to a question answer.")
                .text("Answer or dismiss the question first, then add it to chat.");
            self.notify(notice);
            return false;
        }
        let name = self.terminal_title(terminal);
        let uuid = self.uuid();
        let Some((link, record)) = context::record(terminal, &name, &selection, &uuid) else {
            return false;
        };
        let label = link
            .get(1..link.find("](").unwrap_or(1))
            .unwrap_or_default();
        let label = label.to_owned();
        let context = record["contextId"].as_str().unwrap_or_default().to_owned();
        self.terminal.records.insert(context, record);
        self.insert_reference(&link, &label);
        self.with_term(terminal, |term| term.vt.clear_selection());
        true
    }

    /// The `context` of a message with these words: the comments on a diff and the terminal's
    /// lines that they link to.
    pub(crate) fn message_context(&self, thread: &str, words: &str) -> Option<Value> {
        let comments = self.review_context(thread, words);
        let lines = self.context_records(words);
        if lines.is_empty() {
            return comments;
        }
        let mut context = comments.unwrap_or_else(|| json!({"version": 1, "records": []}));
        if let Some(records) = context["records"].as_array_mut() {
            records.extend(lines);
        }
        Some(context)
    }

    /// The records of what `words` has a link to, to go with them.
    #[must_use]
    pub fn context_records(&self, words: &str) -> Vec<Value> {
        let links = talia_native_client::quotes::context_links(words);
        let mut records: Vec<Value> = Vec::new();
        for link in links {
            let record = self.terminal.records.get(link.id);
            if let Some(record) = record.filter(|one| !records.contains(one)) {
                records.push(record.clone());
            }
        }
        records
    }

    /// The records of the screen this one takes the place of, for the chips of its drafts.
    pub(crate) fn take_over_records(&mut self, old: &mut Self) {
        let records = std::mem::take(&mut old.terminal.records);
        self.terminal.records.extend(records);
    }

    /// Takes back records that were kept on disk.
    pub(crate) fn keep_records(&mut self, records: Vec<Value>) {
        for record in records {
            if let Some(id) = record["contextId"].as_str() {
                let id = id.to_owned();
                self.terminal.records.insert(id, record);
            }
        }
    }
}
