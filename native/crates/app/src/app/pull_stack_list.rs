//! Stacks on the page of all pull requests: which folded rows are open, and the stack read for the
//! "2/3" of one row.

use std::collections::HashMap;

use serde_json::json;
use talia_native_client::Call;
use talia_native_client::commits::{pulls, refusal_words};
use talia_native_client::pull_list::Entry;
use talia_native_client::pull_stack::Stack;
use talia_native_client::pull_stack_list;
use talia_native_client::time::Millis;

use super::Main;
use super::pulls::Dropdown;

/// What was heard of the stack under the open "2/3".
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Heard {
    Loading,
    Read(Stack, Millis),
    /// The host has the pull request in no stack any more.
    Alone,
    Failed(String),
}

/// The open list under one row's "2/3".
#[derive(Debug)]
pub struct Popover {
    /// The row it stands under.
    pub entry: Entry,
    pub heard: Heard,
    asked: u64,
}

#[derive(Debug, Default)]
pub(crate) struct State {
    /// By folded row: what the person, or choosing one of its layers, last set.
    unfolded: HashMap<String, bool>,
    popover: Option<Popover>,
    asked: u64,
}

impl Main {
    /// Whether this folded row lists its layers. `holds` says that one of them is shown beside.
    #[must_use]
    pub fn pull_stack_unfolded(&self, key: &str, holds: bool) -> bool {
        self.pulls
            .stacks
            .unfolded
            .get(key)
            .copied()
            .unwrap_or(holds)
    }

    pub fn fold_pull_stack(&mut self, key: &str, open: bool) {
        self.pulls.stacks.unfolded.insert(key.to_owned(), open);
    }

    /// Choosing a layer shows where it stands.
    pub(super) fn unfold_stack_of(&mut self, entry: &Entry) {
        if let Some(key) = pull_stack_list::key(entry) {
            self.pulls.stacks.unfolded.insert(key, true);
        }
    }

    /// The open "2/3", while its list is up.
    #[must_use]
    pub fn pull_stack_popover(&self) -> Option<&Popover> {
        let open = self.pulls.menu() == Some(Dropdown::Stack);
        self.pulls.stacks.popover.as_ref().filter(|_| open)
    }

    /// Opens or closes the list under a row's "2/3". The stack is read only now.
    pub fn toggle_pull_stack_popover(&mut self, entry: &Entry) {
        let shown = self.pull_stack_popover();
        if shown.is_some_and(|popover| popover.entry.key() == entry.key()) {
            self.close_pull_menu();
            return;
        }
        if self.pulls.menu() != Some(Dropdown::Stack) {
            self.toggle_pull_menu(Dropdown::Stack);
        }
        self.pulls.stacks.popover = Some(Popover {
            entry: entry.clone(),
            heard: Heard::Loading,
            asked: 0,
        });
        self.read_pull_stack_popover();
    }

    pub fn read_pull_stack_popover(&mut self) {
        self.pulls.stacks.asked += 1;
        let asked = self.pulls.stacks.asked;
        let Some(popover) = self.pulls.stacks.popover.as_mut() else {
            return;
        };
        popover.asked = asked;
        if matches!(popover.heard, Heard::Failed(_)) {
            popover.heard = Heard::Loading;
        }
        let entry = &popover.entry;
        let payload = json!({
            "projectId": entry.project_id,
            "host": entry.host,
            "repository": entry.repository,
            "number": entry.number,
        });
        let call = Call::read(pulls::STACK, payload);
        self.call(call, move |main, answer| {
            let now = main.time_noted();
            let Some(popover) = main.pulls.stacks.popover.as_mut() else {
                return;
            };
            // Another row's, or an older try's.
            if popover.asked != asked {
                return;
            }
            popover.heard = match &answer {
                Ok(value) => {
                    Stack::read(value).map_or(Heard::Alone, |stack| Heard::Read(stack, now))
                }
                Err(refusal) => Heard::Failed(refusal_words(&refusal)),
            };
        });
    }

    /// A layer of the list is chosen: it is shown beside the list of all of them.
    pub fn choose_stack_layer(&mut self, number: u64) {
        let Some(popover) = self.pull_stack_popover() else {
            return;
        };
        let entry = Entry {
            number,
            ..popover.entry.clone()
        };
        self.close_pull_menu();
        self.select_pull(&entry);
    }
}
