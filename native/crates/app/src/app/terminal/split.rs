//! A terminal tab split into parts, as the web app's panel has it: up to four shells beside each
//! other or one under another, one of which is the one in use. The tab keeps the id it was opened
//! with, also when the shell of that id is gone.

use super::Id;
use crate::app::Main;
use crate::app::right::Surface;

/// `MAX_TERMINALS_PER_GROUP`.
pub const MOST_PARTS: usize = 4;

/// The parts of a tab that was split. A tab without one holds the terminal of its own id.
pub struct Group {
    pub(super) parts: Vec<String>,
    active: String,
    /// One under another, not beside.
    vertical: bool,
}

impl Main {
    /// The terminals of a tab of the open thread, first to last.
    #[must_use]
    pub fn terminal_parts(&self, tab: &str) -> Vec<String> {
        self.parts_in(self.thread_id().unwrap_or_default(), tab)
    }

    pub(super) fn parts_in(&self, thread: &str, tab: &str) -> Vec<String> {
        let group = self
            .terminal
            .groups
            .get(&(thread.to_owned(), tab.to_owned()));
        group.map_or_else(|| vec![tab.to_owned()], |group| group.parts.clone())
    }

    /// The terminal of a tab that is in use.
    #[must_use]
    pub fn terminal_active(&self, tab: &str) -> String {
        let group = self
            .term_id(tab)
            .and_then(|id| self.terminal.groups.get(&id));
        group.map_or_else(|| tab.to_owned(), |group| group.active.clone())
    }

    /// The parts of this tab stand one under another.
    #[must_use]
    pub fn terminal_stacked(&self, tab: &str) -> bool {
        let group = self
            .term_id(tab)
            .and_then(|id| self.terminal.groups.get(&id));
        group.is_some_and(|group| group.vertical)
    }

    /// The terminal in use of the tab that the panel shows.
    #[must_use]
    pub fn shown_terminal(&self) -> Option<String> {
        match self.surface() {
            Some(Surface::Terminal(tab)) => Some(self.terminal_active(tab)),
            _ => None,
        }
    }

    /// The tab that holds a terminal of this thread.
    fn terminal_tab(&self, thread: &str, terminal: &str) -> String {
        let mut groups = self.terminal.groups.iter();
        let holds = groups
            .find(|((of, _), group)| of == thread && group.parts.iter().any(|one| one == terminal));
        holds.map_or_else(|| terminal.to_owned(), |((_, tab), _)| tab.clone())
    }

    /// Shows the tab of a terminal of the open thread, with that terminal in use.
    pub fn show_terminal(&mut self, terminal: &str) {
        let Some(thread) = self.thread_id() else {
            return;
        };
        let tab = self.terminal_tab(thread, terminal);
        self.open_surface(Surface::Terminal(tab));
        self.activate_terminal(terminal);
    }

    /// This part is the one in use now.
    pub fn activate_terminal(&mut self, terminal: &str) {
        let Some(thread) = self.thread_id() else {
            return;
        };
        let tab = self.terminal_tab(thread, terminal);
        let group = self.term_id(&tab);
        if let Some(group) = group.and_then(|id| self.terminal.groups.get_mut(&id)) {
            terminal.clone_into(&mut group.active);
        }
    }

    /// The panel shows a terminal tab that has room for another part.
    #[must_use]
    pub fn can_split_terminal(&self) -> bool {
        let Some(Surface::Terminal(tab)) = self.surface() else {
            return false;
        };
        self.terminal_parts(tab).len() < MOST_PARTS && self.terminal_place().is_some()
    }

    /// A new shell beside the one in use, or under it. The whole tab goes the way of the last
    /// split, as in the web app. Returns the new terminal.
    pub fn split_terminal(&mut self, vertical: bool) -> Option<String> {
        if !self.can_split_terminal() {
            return None;
        }
        let Some(Surface::Terminal(tab)) = self.surface() else {
            return None;
        };
        let key = self.term_id(&tab.clone())?;
        let new = self.free_terminal_id()?;
        let group = { self.terminal.groups.entry(key.clone()) }.or_insert_with(|| Group {
            parts: vec![key.1],
            active: String::new(),
            vertical: false,
        });
        group.parts.push(new.clone());
        group.active.clone_from(&new);
        group.vertical = vertical;
        Some(new)
    }

    /// To the next part of the tab, or the one before. Returns it.
    pub fn step_terminal(&mut self, back: bool) -> Option<String> {
        let Some(Surface::Terminal(tab)) = self.surface() else {
            return None;
        };
        let parts = self.terminal_parts(tab);
        let active = self.terminal_active(tab);
        let at = parts.iter().position(|one| *one == active)?;
        let step = if back { parts.len() - 1 } else { 1 };
        let next = parts[(at + step) % parts.len()].clone();
        self.activate_terminal(&next);
        Some(next)
    }

    /// Takes one terminal of a thread away, without asking: its part of the tab, or the tab when
    /// it was the only one.
    pub(super) fn drop_terminal(&mut self, thread: &str, terminal: &str) {
        let tab = self.terminal_tab(thread, terminal);
        let key = (thread.to_owned(), tab.clone());
        if let Some(group) = self.terminal.groups.get_mut(&key)
            && group.parts.len() > 1
        {
            let Some(at) = group.parts.iter().position(|one| one == terminal) else {
                return;
            };
            group.parts.remove(at);
            if group.active == terminal {
                group
                    .active
                    .clone_from(&group.parts[at.min(group.parts.len() - 1)]);
            }
            self.closed_terminal(thread, terminal);
            return;
        }
        self.drop_surface(thread, &Surface::Terminal(tab).id());
    }

    /// The tab of a terminal has gone, with all its parts.
    pub(in crate::app) fn closed_terminal_tab(&mut self, thread: &str, tab: &str) {
        let parts = self.parts_in(thread, tab);
        let key: Id = (thread.to_owned(), tab.to_owned());
        self.terminal.groups.remove(&key);
        for terminal in parts {
            self.closed_terminal(thread, &terminal);
        }
    }
}
