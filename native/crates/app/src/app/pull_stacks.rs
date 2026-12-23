//! Stacks in the list of pull requests: which are unfolded, and what opens from the end of a row:
//! the layers of its stack, and its checks.

use std::collections::{HashMap, HashSet};

use serde_json::Value;
use talia_native_client::Call;
use talia_native_client::commits::pulls::{self, Check, Detail};
use talia_native_client::issues;
use talia_native_client::pull_list::Entry;
use talia_native_client::pull_list_stack::key_of;
use talia_native_client::pull_stack::Stack;
use talia_native_client::time::Millis;

use super::Main;
use super::pulls::Dropdown;

/// The row whose layers or checks are open.
#[derive(Clone, Debug)]
pub struct About {
    /// The key of what was pressed: a folded stack shows the checks of one of its layers.
    pub anchor: String,
    pub entry: Entry,
}

/// What was read of one pull request. An answer stays while it is asked for again.
#[derive(Debug)]
pub struct Read<T> {
    /// Which asking is the newest.
    asked: u64,
    pub data: Option<T>,
    pub loading: bool,
    pub error: Option<String>,
    /// When `data` was answered.
    pub at: Millis,
}

impl<T> Default for Read<T> {
    fn default() -> Self {
        Self {
            asked: 0,
            data: None,
            loading: false,
            error: None,
            at: 0,
        }
    }
}

type Reads<T> = HashMap<String, Read<T>>;

#[derive(Default)]
pub struct State {
    unfolded: HashSet<String>,
    /// The stack that has the pull request beside the list.
    held: Option<String>,
    about: Option<About>,
    every_check: bool,
    asked: u64,
    /// By [`Entry::key`]; nothing inside where the pull request is in no stack any more.
    layers: Reads<Option<Stack>>,
    checks: Reads<Vec<Check>>,
}

impl State {
    /// Whether the rows of this stack are shown.
    #[must_use]
    pub fn is_open(&self, stack: &str) -> bool {
        self.unfolded.contains(stack)
    }

    #[must_use]
    pub fn about(&self) -> Option<&About> {
        self.about.as_ref()
    }

    /// Whether the checks that are over are shown beside those that are not.
    #[must_use]
    pub fn every_check(&self) -> bool {
        self.every_check
    }

    #[must_use]
    pub fn layers(&self, entry: &Entry) -> Option<&Read<Option<Stack>>> {
        self.layers.get(&entry.key())
    }

    #[must_use]
    pub fn checks(&self, entry: &Entry) -> Option<&Read<Vec<Check>>> {
        self.checks.get(&entry.key())
    }
}

impl Main {
    pub fn toggle_pull_stack(&mut self, stack: &str) {
        let unfolded = &mut self.pulls.stacks.unfolded;
        if !unfolded.remove(stack) {
            unfolded.insert(stack.to_owned());
        }
    }

    pub fn toggle_every_check(&mut self) {
        let every = &mut self.pulls.stacks.every_check;
        *every = !*every;
    }

    /// Opens the layers or the checks of a row under what was pressed, or closes them.
    pub fn toggle_pull_row_menu(&mut self, menu: Dropdown, anchor: &str, entry: &Entry) {
        let open = self.pulls.menu == Some(menu) && { self.pulls.stacks.about() }
            .is_some_and(|about| about.anchor == anchor);
        self.close_pull_menu();
        if open {
            return;
        }
        self.pulls.menu = Some(menu);
        self.pulls.stacks.every_check = false;
        self.pulls.stacks.about = Some(About {
            anchor: anchor.to_owned(),
            entry: entry.clone(),
        });
        if menu == Dropdown::Stack {
            self.read_pull_layers(entry);
        } else {
            self.read_pull_checks(entry);
        }
    }

    pub fn read_pull_layers(&mut self, entry: &Entry) {
        self.read_of_row(
            entry,
            Call::read(pulls::STACK, reference(entry)),
            |stacks| &mut stacks.layers,
            serde_json::from_value::<Option<Stack>>,
        );
    }

    fn read_pull_checks(&mut self, entry: &Entry) {
        let mut payload = reference(entry);
        payload["allowStale"] = false.into();
        self.read_of_row(
            entry,
            Call::read(pulls::DETAIL, payload),
            |stacks| &mut stacks.checks,
            |detail| serde_json::from_value::<Detail>(detail).map(|detail| detail.checks),
        );
    }

    fn read_of_row<T: 'static>(
        &mut self,
        entry: &Entry,
        call: Call,
        reads: fn(&mut State) -> &mut Reads<T>,
        parse: fn(Value) -> serde_json::Result<T>,
    ) {
        let stacks = &mut self.pulls.stacks;
        stacks.asked += 1;
        let number = stacks.asked;
        let key = entry.key();
        let read = reads(stacks).entry(key.clone()).or_default();
        read.asked = number;
        read.loading = true;
        read.error = None;
        self.call(call, move |main, answer| {
            let now = main.time_noted();
            let read = reads(&mut main.pulls.stacks).entry(key).or_default();
            if read.asked != number {
                return;
            }
            read.loading = false;
            let answer = answer
                .map_err(|refusal| issues::said(&refusal))
                .and_then(|value| parse(value).map_err(|error| error.to_string()));
            match answer {
                Ok(answer) => {
                    read.data = Some(answer);
                    read.at = now;
                }
                Err(error) => read.error = Some(error),
            }
        });
    }

    /// The layer of a stack is shown beside the list, in the place of the row it was asked from.
    pub fn select_pull_layer(&mut self, from: &Entry, number: u64) {
        self.close_pull_menu();
        let layer = Entry {
            number,
            ..from.clone()
        };
        self.select_pull(&layer);
    }

    /// The rows or the chosen one changed: the stack that has it unfolds once, and what a row
    /// that is gone had open closes.
    pub(super) fn follow_pull_rows(&mut self) {
        if self.pulls.chosen().is_none() && self.pulls.stacks.about.is_none() {
            self.pulls.stacks.held = None;
            return;
        }
        let groups = self.pulls.groups();
        let mut rows = groups.iter().flat_map(|group| &group.entries);
        let chosen = self.pulls.chosen();
        let held = chosen.and_then(|chosen| key_of(rows.clone().find(|row| chosen.is(row))?));
        let gone = { self.pulls.stacks.about.as_ref() }
            .is_some_and(|about| !rows.any(|row| row.key() == about.entry.key()));
        if held != self.pulls.stacks.held {
            self.pulls.stacks.unfolded.extend(held.clone());
            self.pulls.stacks.held = held;
        }
        if gone {
            self.pulls.stacks.about = None;
            if matches!(self.pulls.menu, Some(Dropdown::Stack | Dropdown::Checks)) {
                self.pulls.menu = None;
            }
        }
    }
}

fn reference(entry: &Entry) -> Value {
    let host = Some(entry.host.as_str());
    pulls::reference(&entry.project_id, &entry.repository, entry.number, host)
}
