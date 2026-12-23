//! What a message takes along without it being copied into its words: each is a chip in the field
//! and a record beside the words ([`talia_native_client::context`]).

use std::collections::BTreeMap;

use rune::PointerPress;
use serde_json::Value;
use talia_native_client::context::{self, Record};

use super::Main;
use crate::app::notices::Notice;

#[derive(Default)]
pub struct State {
    /// By context id. One counts while its chip is in a message.
    records: BTreeMap<String, Record>,
    /// The menu of a terminal, where it was right-clicked.
    menu: Option<TerminalMenu>,
}

pub struct TerminalMenu {
    thread: String,
    pub terminal: String,
    pub at: PointerPress,
    /// What was selected when it was opened.
    pub selected: Option<String>,
}

impl Main {
    /// Puts the chip of `record` into the message, unless one for the same is in it.
    fn add_context(&mut self, record: Record) {
        let mut held = { self.context.records.values() }.filter(|one| one.same(&record));
        let there = held.any(|one| {
            let link = one.link();
            self.draft.pills().any(|(_, id)| id == link)
        });
        if !there {
            self.insert_reference(record.link(), &record.label);
            self.context
                .records
                .insert(record.context_id.clone(), record);
        }
    }

    /// The `context` of a message with these words: the comments and the rest that they point at.
    pub(crate) fn message_context(&self, thread: &str, words: &str) -> Option<Value> {
        let comments = self.review_context(thread, words);
        context::with(comments, words, self.context.records.values())
    }

    /// The records that any of these texts points at, to be kept with them.
    pub(super) fn linked_context(&self, texts: &[&str]) -> Vec<Record> {
        let linked = |one: &&Record| {
            let link = format!("]({})", one.href());
            texts.iter().any(|text| text.contains(&link))
        };
        { self.context.records.values() }
            .filter(linked)
            .cloned()
            .collect()
    }

    /// What was kept with a draft.
    pub(super) fn restore_context(&mut self, records: Vec<Record>) {
        for record in records {
            self.context
                .records
                .insert(record.context_id.clone(), record);
        }
    }

    /// The menu of a terminal, while it is open.
    #[must_use]
    pub fn terminal_menu(&self) -> Option<&TerminalMenu> {
        let menu = self.context.menu.as_ref()?;
        (Some(menu.thread.as_str()) == self.thread_id()).then_some(menu)
    }

    pub fn open_terminal_menu(&mut self, terminal: &str, at: PointerPress) {
        let Some(thread) = self.thread_id().map(str::to_owned) else {
            return;
        };
        self.close_menu();
        self.context.menu = Some(TerminalMenu {
            thread,
            terminal: terminal.to_owned(),
            at,
            selected: self.terminal_selected(terminal),
        });
    }

    pub fn close_terminal_menu(&mut self) {
        self.context.menu = None;
    }

    /// "Add to chat" on the selected output of a terminal of the open thread. `selected` is what
    /// was selected when it was asked for: output that moved the selection since makes it nothing,
    /// as the line numbers would be of other lines.
    pub fn add_terminal_context(&mut self, terminal: &str, selected: &str) {
        if self.terminal_selected(terminal).as_deref() != Some(selected) {
            return;
        }
        // Answers are plain text, so a terminal excerpt cannot ride along with one.
        if self.ask().is_some() {
            let notice = Notice::info("Terminal output can't be added to a question answer.")
                .text("Answer or dismiss the question first, then add it to chat.");
            self.notify(notice);
            return;
        }
        let Some(lines) = self.terminal_selected_lines(terminal) else {
            return;
        };
        let label = self.terminal_title(terminal);
        let id = self.new_id("context").replace(':', "-");
        if let Some(record) = context::terminal(&id, terminal, &label, lines, selected) {
            self.add_context(record);
            self.terminal_unselect(terminal);
        }
    }
}
